#include "cloudleaf_native.h"
#include "clipboard.h"
#include "../settings-ui/clipboard_preview_protocol.h"

#include <fcitx-utils/event.h>
#include <fcitx-utils/misc.h>
#include <fcitx/action.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addonmanager.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputcontextmanager.h>
#include <fcitx/inputmethodengine.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <fcitx/menu.h>
#include <fcitx/statusarea.h>
#include <fcitx/surroundingtext.h>
#include <fcitx/userinterfacemanager.h>

#include <algorithm>
#include <array>
#include <cerrno>
#include <chrono>
#include <cstdlib>
#include <filesystem>
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>
#include <dlfcn.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;

namespace {

namespace fx = fcitx;
using Session = std::shared_ptr<CloudleafSession>;
using Runtime = std::unique_ptr<CloudleafRuntime, decltype(&cloudleaf_runtime_free)>;

constexpr uint64_t pollInterval = 400000;

enum Tool : uint32_t {
    CandidateTranslation = 1,
    SelectedTranslation,
    CandidateDefinition,
    SelectedDefinition,
    Confirm,
    KeepOriginal,
    CommitOriginal,
    AllowOnce,
    OpenSettings,
    CopyResult,
};

std::string copyText(CloudleafText text) {
    if (text.length == 0) {
        return {};
    }
    return {reinterpret_cast<const char *>(text.bytes), text.length};
}

CloudleafText pathText(const std::string &path) {
    return {reinterpret_cast<const uint8_t *>(path.data()), path.size()};
}

std::string userDirectory(const char *variable, const char *fallback) {
    auto base = std::filesystem::path();
    if (const auto *configured = std::getenv(variable); configured && *configured) {
        base = configured;
    }
    if (!base.is_absolute()) {
        const auto *home = std::getenv("HOME");
        if (!home || !std::filesystem::path(home).is_absolute()) {
            return {};
        }
        base = std::filesystem::path(home) / fallback;
    }
    return (base / "cloudleaf").string();
}

Runtime openRuntime() {
    const auto config = userDirectory("XDG_CONFIG_HOME", ".config");
    const auto users = userDirectory("XDG_DATA_HOME", ".local/share");
    if (config.empty() || users.empty() || cloudleaf_native_abi_version() != 2) {
        return {nullptr, cloudleaf_runtime_free};
    }
    return {cloudleaf_runtime_new(pathText(config), pathText(users)), cloudleaf_runtime_free};
}

std::string helperPath() {
    Dl_info module;
    if (!dladdr(reinterpret_cast<const void *>(&openRuntime), &module) || !module.dli_fname) {
        return {};
    }
    const auto path = std::filesystem::path(module.dli_fname).parent_path() / "cloudleaf-translation-panel";
    return path.is_absolute() ? path.string() : std::string{};
}

bool canUse(const fx::InputContext &context) {
    const auto flags = context.capabilityFlags();
    return context.hasFocus() &&
           !flags.testAny(fx::CapabilityFlag::PasswordOrSensitive) &&
           !flags.test(fx::CapabilityFlag::Disable);
}

void refresh(fx::InputContext &context, const Session &session);

void deliver(fx::InputContext &context, const Session &session) {
    const auto commit = cloudleaf_session_prepare_commit(session.get());
    const auto text = copyText(commit.text);
    const auto target = context.watch();
    if (commit.id) {
        if (text.empty() || !canUse(context) ||
            !cloudleaf_session_begin_commit(session.get(), commit.id, commit.document, commit.epoch)) {
            cloudleaf_session_finish_commit(session.get(), commit.id, CLOUDLEAF_COMMIT_NOT_APPLIED);
            return;
        }
        // commitString 可以触发焦点和前端回调，其返回没有目标应用的写入回执。
        context.commitString(text);
        if (!cloudleaf_session_finish_commit(session.get(), commit.id, CLOUDLEAF_COMMIT_UNKNOWN)) {
            return;
        }
    }
    if (auto *current = target.get(); current && canUse(*current)) {
        refresh(*current, session);
    }
}

class Candidate final : public fx::CandidateWord {
public:
    Candidate(fx::Text text, const Session &session, fx::InputContext &context,
              uint64_t revision, size_t index)
        : fx::CandidateWord(std::move(text)), session_(session),
          context_(context.watch()), revision_(revision), index_(index) {}

    void select(fx::InputContext *context) const override {
        const auto session = session_.lock();
        if (session && context && context == context_.get() && canUse(*context) &&
            cloudleaf_session_select(session.get(), revision_, index_)) {
            [[maybe_unused]] const auto page = context->inputPanel().candidateList();
            deliver(*context, session);
        }
    }

private:
    std::weak_ptr<CloudleafSession> session_;
    fx::TrackableObjectReference<fx::InputContext> context_;
    uint64_t revision_;
    size_t index_;
};

class CandidatePage final : public fx::CandidateList, public fx::PageableCandidateList {
public:
    CandidatePage(fx::InputContext &context, const Session &session, const CloudleafFrame &frame)
        : context_(context.watch()), session_(session), revision_(frame.revision),
          page_(static_cast<int>(frame.page_start / frame.page_size)),
          totalPages_(static_cast<int>((frame.candidate_count + frame.page_size - 1) / frame.page_size)) {
        const auto end = std::min(frame.page_start + frame.page_size, frame.candidate_count);
        for (size_t index = frame.page_start; index < end; ++index) {
            fx::Text text(copyText(cloudleaf_session_candidate(session.get(), frame.revision, index)));
            const auto annotation = copyText(
                cloudleaf_session_candidate_annotation(session.get(), frame.revision, index));
            if (!annotation.empty()) {
                text.append("  " + annotation);
            }
            candidates_.push_back(std::make_unique<Candidate>(
                std::move(text), session, context, frame.revision, index));
            labels_.emplace_back(std::to_string(index - frame.page_start + 1) + ".");
            if (frame.highlighted == index) {
                highlighted_ = static_cast<int>(index - frame.page_start);
            }
        }
        setPageable(this);
    }

    const fx::Text &label(int index) const override { return labels_.at(index); }
    const fx::CandidateWord &candidate(int index) const override { return *candidates_.at(index); }
    int size() const override { return static_cast<int>(candidates_.size()); }
    int cursorIndex() const override { return highlighted_; }
    fx::CandidateLayoutHint layoutHint() const override { return fx::CandidateLayoutHint::NotSet; }
    int currentPage() const override { return page_; }
    int totalPages() const override { return totalPages_; }
    bool hasPrev() const override { return page_ > 0; }
    bool hasNext() const override { return page_ + 1 < totalPages_; }
    bool usedNextBefore() const override { return hasPrev(); }
    void prev() override { if (hasPrev()) move(CLOUDLEAF_PAGE_UP); }
    void next() override { if (hasNext()) move(CLOUDLEAF_PAGE_DOWN); }

private:
    void move(uint32_t key) {
        const auto session = session_.lock();
        auto *context = context_.get();
        if (!session || !context || !canUse(*context) ||
            cloudleaf_session_frame(session.get()).revision != revision_) {
            return;
        }
        // 刷新会替换当前候选对象，保留旧页到回调返回。
        [[maybe_unused]] const auto currentPage = context->inputPanel().candidateList();
        if (cloudleaf_session_key(session.get(), key, 0)) {
            refresh(*context, session);
        }
    }

    fx::TrackableObjectReference<fx::InputContext> context_;
    std::weak_ptr<CloudleafSession> session_;
    uint64_t revision_;
    int page_;
    int totalPages_;
    int highlighted_ = -1;
    std::vector<fx::Text> labels_;
    std::vector<std::unique_ptr<Candidate>> candidates_;
};

void refresh(fx::InputContext &context, const Session &session) {
    auto &panel = context.inputPanel();
    panel.reset();
    if (session) {
        const auto frame = cloudleaf_session_frame(session.get());
        fx::Text composition(copyText(frame.preedit), fx::TextFormatFlag::DontCommit);
        composition.setCursor(static_cast<int>(frame.cursor_bytes));
        const auto flags = context.capabilityFlags();
        if (context.isPreeditEnabled() && flags.test(fx::CapabilityFlag::Preedit) &&
            !flags.test(fx::CapabilityFlag::ClientUnfocusCommit)) {
            panel.setClientPreedit(composition);
        } else {
            panel.setPreedit(composition);
        }
        if (frame.candidate_count > 0 && frame.page_size > 0) {
            panel.setCandidateList(std::make_unique<CandidatePage>(context, session, frame));
        }
        const auto task = cloudleaf_session_task(session.get());
        if (task.id) {
            const auto source = copyText(task.original);
            const auto result = copyText(task.result);
            const auto provider = copyText(task.provider);
            auto message = copyText(task.message);
            if (task.kind == SelectedTranslation && !result.empty()) {
                message = "仅预览，保留应用选区 · " + message;
            } else if (task.kind == CandidateTranslation && task.state == 2 && (task.flags & 1)) {
                message = "译文含风险提示。确认将接受此风险 · " + message;
            } else if (task.kind == CandidateTranslation && task.state == 5) {
                message = "配置已复核。再次确认写入当前文档。";
            }
            if (task.state == CLOUDLEAF_TASK_CONSENT) {
                const auto direction = task.kind == SelectedTranslation ? "英译中" : "中译英";
                const auto target = task.flags & CLOUDLEAF_TASK_CONSENT_REQUIRES_KEY
                    ? "在线服务，使用该端点的 API Key" : "本机回环服务，无需密钥";
                message = std::string(direction) + " · " + target
                    + " · 仅在选择「本次允许发送」后提交下方原文";
            }
            panel.setAuxUp(fx::Text(provider.empty() ? message : provider + " · " + message));
            panel.setAuxDown(fx::Text(task.state == CLOUDLEAF_TASK_CONSENT ? source :
                (source.empty() || result.empty() ? result : source + "\n" + result)));
        }
    }
    const auto target = context.watch();
    context.updatePreedit();
    if (auto *current = target.get()) {
        current->updateUserInterface(fx::UserInterfaceComponent::InputPanel);
    }
}

struct ContextState final : fx::InputContextProperty {
    Session session;
    uint64_t document = 0;
    uint64_t epoch = 0;
    uint64_t visibleTask = 0;
    uint32_t visibleTaskState = 0;
    unsigned int selectionCursor = 0;
    unsigned int selectionAnchor = 0;
    bool active = false;
    // 按输入上下文持久化中英文模式，避免切应用或失焦后被强制重置为中文。
    bool englishMode = false;
};

bool ownsTaskSource(const fx::InputContext &context, const ContextState &state,
                    const CloudleafTask &task) {
    if (task.kind != SelectedTranslation && task.kind != SelectedDefinition) {
        return true;
    }
    const auto &selection = context.surroundingText();
    return context.capabilityFlags().test(fx::CapabilityFlag::SurroundingText) &&
           selection.isValid() && state.selectionAnchor == selection.anchor() &&
           state.selectionCursor == selection.cursor() && selection.selectedText() == copyText(task.original);
}

void reportClipboard(fx::InputContext &context, cloudleaf::clipboard::Result result) {
    using C = cloudleaf::clipboard::Result;
    const char *message = "系统剪贴板状态无法识别";
    switch (result) {
    case C::Copied: message = "已复制到系统剪贴板"; break;
    case C::Pending: message = "正在复制到系统剪贴板"; break;
    case C::NoDisplay: message = "没有可确认的 X11 或 Wayland 会话"; break;
    case C::NoProtocol: message = "当前 Wayland 会话缺少可用的剪贴板控制协议或具有多个座席"; break;
    case C::MissingOwner: message = "找不到云笺剪贴板程序，请检查发行组件"; break;
    case C::InvalidText: message = "内容为空、格式无效或超出 64 KiB"; break;
    case C::Busy: message = "正在处理上一次复制，请稍候"; break;
    case C::Failed: message = "无法取得系统剪贴板所有权，请检查图形会话和运行依赖"; break;
    case C::Timeout: message = "复制等待超时，未得到系统剪贴板确认"; break;
    case C::Idle: return;
    }
    context.inputPanel().setAuxUp(fx::Text(message));
    context.updateUserInterface(fx::UserInterfaceComponent::InputPanel);
}

struct NormalizedKey {
    uint32_t kind;
    uint32_t scalar = 0;
};

std::optional<NormalizedKey> normalize(const fx::Key &key) {
    const fx::KeyStates command = {fx::KeyState::Ctrl, fx::KeyState::Alt, fx::KeyState::Super,
                                   fx::KeyState::Super2, fx::KeyState::Meta, fx::KeyState::Hyper,
                                   fx::KeyState::Hyper2};
    if (key.states().testAny(command)) {
        return std::nullopt;
    }
    switch (key.sym()) {
    case FcitxKey_BackSpace: return NormalizedKey{CLOUDLEAF_BACKSPACE};
    case FcitxKey_space: return NormalizedKey{CLOUDLEAF_SPACE};
    case FcitxKey_Return:
    case FcitxKey_KP_Enter: return NormalizedKey{CLOUDLEAF_ENTER};
    case FcitxKey_Escape: return NormalizedKey{CLOUDLEAF_ESCAPE};
    case FcitxKey_Up: return NormalizedKey{CLOUDLEAF_UP};
    case FcitxKey_Down: return NormalizedKey{CLOUDLEAF_DOWN};
    case FcitxKey_Left: return NormalizedKey{CLOUDLEAF_LEFT};
    case FcitxKey_Right: return NormalizedKey{CLOUDLEAF_RIGHT};
    case FcitxKey_Page_Up: return NormalizedKey{CLOUDLEAF_PAGE_UP};
    case FcitxKey_Page_Down: return NormalizedKey{CLOUDLEAF_PAGE_DOWN};
    default:
        const auto scalar = fx::Key::keySymToUnicode(key.sym());
        return scalar ? std::optional<NormalizedKey>{{CLOUDLEAF_CHAR, scalar}} : std::nullopt;
    }
}

class CloudleafEngine final : public fx::InputMethodEngineV2 {
public:
    CloudleafEngine(fx::Instance &instance, Runtime runtime)
        : instance_(instance), runtime_(std::move(runtime)), mode_(*this), helper_(helperPath()),
          clipboard_(helper_.empty() ? std::string() :
                     (std::filesystem::path(helper_).parent_path() / "cloudleaf-clipboard-owner").string()),
          tools_{{{*this, CandidateTranslation, "翻译当前候选为英文"},
                  {*this, SelectedTranslation, "预览所选英文的中文译文"},
                  {*this, CandidateDefinition, "查看当前候选的释义"},
                  {*this, SelectedDefinition, "查询所选词语"},
                  {*this, Confirm, "确认翻译"},
                  {*this, KeepOriginal, "保留原文并关闭"},
                  {*this, CommitOriginal, "提交输入原文"},
                  {*this, AllowOnce, "本次允许发送"},
                  {*this, OpenSettings, "打开云笺设置"},
                  {*this, CopyResult, "复制当前译文或释义"}}} {
        if (!runtime_ || !instance.inputContextManager().registerProperty("cloudleaf.context", &states_)) {
            return;
        }
        mode_.registerAction("cloudleaf.mode", &instance.userInterfaceManager());
        toolAction_.setShortText("云笺输入与翻译");
        toolAction_.setMenu(&toolMenu_);
        if (toolAction_.registerAction("cloudleaf.tools", &instance.userInterfaceManager())) {
            for (size_t i = 0; i < tools_.size(); ++i) {
                toolMenu_.addAction(&tools_[i]);
                tools_[i].registerAction("cloudleaf.tool." + std::to_string(i), &instance.userInterfaceManager());
            }
        }
        focusOut_ = instance.watchEvent(fx::EventType::InputContextFocusOut,
            fx::EventWatcherPhase::PreInputMethod, [this](fx::Event &event) {
                auto *context = static_cast<fx::FocusOutEvent &>(event).inputContext();
                clear(*context, CLOUDLEAF_FOCUS_LOST);
            });
        capabilityChanged_ = instance.watchEvent(fx::EventType::InputContextCapabilityChanged,
            fx::EventWatcherPhase::PreInputMethod, [this](fx::Event &event) {
                auto &context = *static_cast<fx::CapabilityChangedEvent &>(event).inputContext();
                if (!canUse(context)) {
                    clear(context, CLOUDLEAF_FOCUS_LOST);
                }
            });
        timer_ = instance.eventLoop().addTimeEvent(CLOCK_MONOTONIC,
            fx::now(CLOCK_MONOTONIC) + pollInterval, 0,
            [this](fx::EventSourceTime *source, uint64_t) {
                poll();
                source->setNextInterval(pollInterval);
                source->setOneShot();
                return true;
            });
    }

    ~CloudleafEngine() override {
        timer_.reset();
        capabilityChanged_.reset();
        focusOut_.reset();
        closePreview();
        if (states_.registered()) {
            instance_.inputContextManager().foreach([this](fx::InputContext *context) {
                auto *state = context->propertyFor(&states_);
                context->statusArea().removeAction(&mode_);
                context->statusArea().removeAction(&toolAction_);
                if (state->session) {
                    context->inputPanel().reset();
                    state->session.reset();
                }
                return true;
            });
        }
        if (mode_.id()) {
            instance_.userInterfaceManager().unregisterAction(&mode_);
        }
        if (toolAction_.id()) {
            instance_.userInterfaceManager().unregisterAction(&toolAction_);
            for (auto &tool : tools_) {
                instance_.userInterfaceManager().unregisterAction(&tool);
            }
        }
    }

    void activate(const fx::InputMethodEntry &, fx::InputContextEvent &event) override {
        auto *context = event.inputContext();
        if (!states_.registered()) {
            return;
        }
        auto *state = context->propertyFor(&states_);
        state->active = true;
        if (canUse(*context) && activateContext(*context, *state)) {
            registerActions(*context);
        }
    }

    void deactivate(const fx::InputMethodEntry &, fx::InputContextEvent &event) override {
        clear(*event.inputContext(), CLOUDLEAF_DEACTIVATE);
    }

    void reset(const fx::InputMethodEntry &, fx::InputContextEvent &event) override {
        clear(*event.inputContext(), CLOUDLEAF_FOCUS_LOST);
    }

    void keyEvent(const fx::InputMethodEntry &, fx::KeyEvent &event) override {
        auto *context = event.inputContext();
        if (event.isRelease() || !states_.registered()) {
            return;
        }
        if (!canUse(*context)) {
            clear(*context, CLOUDLEAF_FOCUS_LOST);
            return;
        }
        auto &state = *context->propertyFor(&states_);
        if (!state.active || !state.session) {
            return;
        }
        const auto session = state.session;
        if ((event.key().states() & fx::KeyState::SimpleMask) == fx::KeyState::Ctrl_Alt_Shift) {
            const auto kind = cloudleaf_session_translation_shortcut(
                session.get(), fx::Key::keySymToUnicode(event.key().sym()));
            if (kind && startTool(*context, state, session, static_cast<Tool>(kind), false)) {
                event.filterAndAccept();
                refresh(*context, session);
            }
            return;
        }
        const auto key = normalize(event.key());
        if (session && key && cloudleaf_session_key(session.get(), key->kind, key->scalar)) {
            event.filterAndAccept();
            const auto watched = context->watch();
            deliver(*context, session);
            if (auto *current = watched.get()) {
                auto &latest = *current->propertyFor(&states_);
                if (latest.session == session) {
                    latest.englishMode = cloudleaf_session_status(session.get()).mode == 1;
                }
            }
        }
    }

private:
    class ToolAction final : public fx::Action {
    public:
        ToolAction(CloudleafEngine &engine, Tool tool, const char *caption)
            : engine_(engine), tool_(tool), caption_(caption) {}
        std::string shortText(fx::InputContext *) const override { return caption_; }
        std::string icon(fx::InputContext *) const override { return {}; }
        void activate(fx::InputContext *context) override { engine_.useTool(context, tool_); }

    private:
        CloudleafEngine &engine_;
        Tool tool_;
        const char *caption_;
    };

    class ModeAction final : public fx::Action {
    public:
        explicit ModeAction(CloudleafEngine &engine) : engine_(engine) {}
        std::string shortText(fx::InputContext *context) const override {
            return engine_.status(context).mode == 1 ? "英" : "中";
        }
        std::string longText(fx::InputContext *context) const override {
            const auto status = engine_.status(context);
            const auto detail = copyText(status.detail);
            const auto identity = copyText(status.resource_sha256);
            std::string result = "切换云笺中英文模式";
            if (!detail.empty()) {
                result += " · " + detail;
            }
            if (!identity.empty()) {
                result += " · 资源 " + identity.substr(0, 12);
            }
            return result;
        }
        std::string icon(fx::InputContext *) const override { return {}; }
        void activate(fx::InputContext *context) override { engine_.toggleMode(context); }

    private:
        CloudleafEngine &engine_;
    };

    CloudleafStatus status(fx::InputContext *context) const {
        auto *state = context && states_.registered() ? context->propertyFor(&states_) : nullptr;
        return cloudleaf_session_status(state ? state->session.get() : nullptr);
    }

    void registerActions(fx::InputContext &context) {
        if (mode_.id()) {
            context.statusArea().addAction(fx::StatusGroup::InputMethod, &mode_);
        }
        if (toolAction_.id()) {
            context.statusArea().addAction(fx::StatusGroup::InputMethod, &toolAction_);
        }
    }

    bool activateContext(fx::InputContext &context, ContextState &state) {
        if (!state.session) {
            if (auto *session = cloudleaf_session_open(runtime_.get())) {
                state.session = Session(session, cloudleaf_session_free);
            } else {
                return false;
            }
        }
        if (!state.document) {
            state.document = ++nextDocument_;
        }
        ++state.epoch;
        state.visibleTask = 0;
        state.visibleTaskState = 0;
        cloudleaf_session_bind_context(state.session.get(), state.document, state.epoch, 0);
        cloudleaf_session_lifecycle(state.session.get(), CLOUDLEAF_ACTIVATE);
        const uint32_t desired = state.englishMode ? 1 : 0;
        const auto snapshot = cloudleaf_session_status(state.session.get());
        if (snapshot.mode != desired) {
            cloudleaf_session_mode(state.session.get(), desired);
        }
        return canUse(context);
    }

    void useTool(fx::InputContext *context, Tool tool) {
        if (!context || !canUse(*context) || !states_.registered()) {
            return;
        }
        auto &state = *context->propertyFor(&states_);
        const auto session = state.session;
        if (!session) {
            return;
        }
        if (tool == Confirm) {
            const auto task = cloudleaf_session_task(session.get());
            if (task.kind != CandidateTranslation || (task.state != 2 && task.state != 5)) {
                return;
            }
            if (cloudleaf_session_confirm_task(session.get(), task.id, (task.flags & 1) != 0) && task.state == 5) {
                deliver(*context, session);
                return;
            }
        } else if (tool == KeepOriginal) {
            cloudleaf_session_cancel_task(session.get());
        } else if (tool == AllowOnce) {
            const auto task = cloudleaf_session_task(session.get());
            if (task.state != CLOUDLEAF_TASK_CONSENT || task.id != state.visibleTask ||
                state.visibleTaskState != CLOUDLEAF_TASK_CONSENT) {
                return;
            }
            std::string selection;
            if (task.kind == SelectedTranslation) {
                if (!ownsTaskSource(*context, state, task)) {
                    cloudleaf_session_cancel_task(session.get());
                    refresh(*context, session);
                    return;
                }
                selection = context->surroundingText().selectedText();
            }
            if (!cloudleaf_session_authorize_task(session.get(), task.id, pathText(selection))) {
                return;
            }
        } else if (tool == OpenSettings) {
            if (helper_.empty()) {
                return;
            }
            const auto gui = std::filesystem::path(helper_).parent_path() / "cloudleaf-settings-ui";
            std::error_code error;
            if (std::filesystem::is_regular_file(gui, error)) {
                fx::startProcess({gui.string()});
            } else {
                context->inputPanel().setAuxUp(fx::Text("找不到云笺设置程序，请检查发行组件"));
                context->updateUserInterface(fx::UserInterfaceComponent::InputPanel);
            }
            return;
        } else if (tool == CopyResult) {
            const auto task = cloudleaf_session_task(session.get());
            if (task.id && task.id == state.visibleTask && task.state == state.visibleTaskState &&
                task.result.length && ownsTaskSource(*context, state, task)) {
                const auto text = copyText(task.result);
                const auto result = clipboard_.start(context->display(), text);
                if (result == cloudleaf::clipboard::Result::Pending) {
                    clipboardTask_ = task.id;
                    clipboardText_ = text;
                    clipboardContext_ = context->watch();
                }
                reportClipboard(*context, result);
            }
            return;
        } else if (tool == CommitOriginal) {
            const auto frame = cloudleaf_session_frame(session.get());
            if (cloudleaf_session_literal(session.get(), frame.revision)) {
                deliver(*context, session);
            }
            return;
        } else if (!startTool(*context, state, session, tool, true)) {
            return;
        }
        refresh(*context, session);
    }

    bool startTool(fx::InputContext &context, ContextState &state, const Session &session, Tool tool, bool explain) {
        std::string original;
            if (tool == SelectedTranslation || tool == SelectedDefinition) {
                const auto &source = context.surroundingText();
                const auto span = std::max(source.cursor(), source.anchor()) - std::min(source.cursor(), source.anchor());
                if (!context.capabilityFlags().test(fx::CapabilityFlag::SurroundingText) ||
                    !source.isValid() || span == 0 || span > 4096) {
                    if (explain) {
                        context.inputPanel().setAuxUp(fx::Text("请在支持读取选区的应用中选中一段文字"));
                        context.updateUserInterface(fx::UserInterfaceComponent::InputPanel);
                    }
                    return false;
                }
                original = source.selectedText();
                state.selectionCursor = source.cursor();
                state.selectionAnchor = source.anchor();
            }
            if (cloudleaf_session_start_task(session.get(), tool, pathText(helper_), pathText(original))) {
                return true;
            }
        if (explain) {
            context.inputPanel().setAuxUp(fx::Text("无法启动任务，请检查候选、释义开关或翻译组件"));
            context.updateUserInterface(fx::UserInterfaceComponent::InputPanel);
        }
        return false;
    }

    void toggleMode(fx::InputContext *context) {
        if (!context || !canUse(*context) || !states_.registered()) {
            return;
        }
        auto &state = *context->propertyFor(&states_);
        const auto session = state.session;
        const bool nextEnglish = status(context).mode == 0;
        if (session && cloudleaf_session_mode(session.get(), nextEnglish ? 1 : 0)) {
            state.englishMode = nextEnglish;
            const auto target = context->watch();
            refresh(*context, session);
            if (auto *current = target.get()) {
                mode_.update(current);
            }
        }
    }

    void poll() {
        instance_.inputContextManager().foreach([this](fx::InputContext *context) {
            if (!canUse(*context)) {
                return true;
            }
            auto &state = *context->propertyFor(&states_);
            if (state.active && !state.session && activateContext(*context, state)) {
                registerActions(*context);
            }
            const auto session = state.session;
            if (session && cloudleaf_session_poll(session.get())) {
                mode_.update(context);
            }
            if (session) {
                auto task = cloudleaf_session_task(session.get());
                if (task.id && !ownsTaskSource(*context, state, task)) {
                    cloudleaf_session_cancel_task(session.get());
                    task = cloudleaf_session_task(session.get());
                }
                if (state.visibleTask != task.id || state.visibleTaskState != task.state) {
                    state.visibleTask = task.id;
                    state.visibleTaskState = task.state;
                    refresh(*context, session);
                }
            }
            return true;
        });
        pollClipboard();
    }

    enum class PreviewLaunch { Opened, MissingGui, Failed };

    static bool sendBounded(int fd, const uint8_t *data, size_t size,
                            std::chrono::steady_clock::time_point deadline) {
        size_t offset = 0;
        while (offset < size) {
            const auto remaining = std::chrono::duration_cast<std::chrono::milliseconds>(
                deadline - std::chrono::steady_clock::now()).count();
            if (remaining <= 0) {
                return false;
            }
            pollfd item{fd, POLLOUT, 0};
            const int ready = ::poll(&item, 1, static_cast<int>(remaining));
            if (ready < 0 && errno == EINTR) {
                continue;
            }
            if (ready <= 0) {
                return false;
            }
            const ssize_t sent = ::send(fd, data + offset, size - offset, MSG_NOSIGNAL);
            if (sent < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR)) {
                continue;
            }
            if (sent <= 0) {
                return false;
            }
            offset += static_cast<size_t>(sent);
        }
        return true;
    }

    void reapPreview() {
        if (previewPid_ <= 0) {
            return;
        }
        const pid_t result = ::waitpid(previewPid_, nullptr, WNOHANG);
        if (result == previewPid_ || (result < 0 && errno == ECHILD)) {
            previewPid_ = -1;
        }
    }

    void closePreview() {
        reapPreview();
        if (previewPid_ <= 0) {
            return;
        }
        ::kill(previewPid_, SIGTERM);
        const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(200);
        while (std::chrono::steady_clock::now() < deadline) {
            const pid_t result = ::waitpid(previewPid_, nullptr, WNOHANG);
            if (result == previewPid_ || (result < 0 && errno == ECHILD)) {
                previewPid_ = -1;
                return;
            }
            const struct timespec pause{0, 10000000};
            ::nanosleep(&pause, nullptr);
        }
        ::kill(previewPid_, SIGKILL);
        while (::waitpid(previewPid_, nullptr, 0) < 0 && errno == EINTR) {}
        previewPid_ = -1;
    }

    PreviewLaunch openClipboardPreview(uint64_t taskId, const std::string &text) {
        if (helper_.empty()) {
            return PreviewLaunch::MissingGui;
        }
        const auto gui = std::filesystem::path(helper_).parent_path() / "cloudleaf-settings-ui";
        std::error_code fsError;
        if (!std::filesystem::is_regular_file(gui, fsError)) {
            return PreviewLaunch::MissingGui;
        }
        uint8_t header[CL_CLIPBOARD_PREVIEW_HEADER_BYTES];
        if (!cl_preview_encode_header(header, taskId, text.size())) {
            return PreviewLaunch::Failed;
        }
        // 单实例预览：重新请求复制时关闭旧预览窗，避免堆积多个窗口。
        closePreview();
        int sockets[2];
        if (::socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, sockets) != 0) {
            return PreviewLaunch::Failed;
        }
        const int flags = ::fcntl(sockets[0], F_GETFL);
        if (flags < 0 || ::fcntl(sockets[0], F_SETFL, flags | O_NONBLOCK) < 0) {
            ::close(sockets[0]);
            ::close(sockets[1]);
            return PreviewLaunch::Failed;
        }
        posix_spawn_file_actions_t actions;
        int error = ::posix_spawn_file_actions_init(&actions);
        pid_t child = -1;
        if (error == 0) {
            error = ::posix_spawn_file_actions_adddup2(&actions, sockets[1], STDIN_FILENO);
            if (error == 0) {
                error = ::posix_spawn_file_actions_addopen(&actions, STDOUT_FILENO, "/dev/null", O_WRONLY, 0);
            }
            if (error == 0) {
                error = ::posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0);
            }
            if (error == 0) {
                const auto program = gui.string();
                const char *argv[] = {program.c_str(), "--clipboard-preview", nullptr};
                error = ::posix_spawn(&child, program.c_str(), &actions, nullptr,
                                      const_cast<char *const *>(argv), environ);
            }
            ::posix_spawn_file_actions_destroy(&actions);
        }
        ::close(sockets[1]);
        if (error != 0 || child <= 0) {
            ::close(sockets[0]);
            return error == ENOENT ? PreviewLaunch::MissingGui : PreviewLaunch::Failed;
        }
        const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(500);
        const bool sent = sendBounded(sockets[0], header, sizeof(header), deadline) &&
                          sendBounded(sockets[0], reinterpret_cast<const uint8_t *>(text.data()),
                                      text.size(), deadline);
        ::close(sockets[0]);
        if (!sent) {
            previewPid_ = child;
            closePreview();
            return PreviewLaunch::Failed;
        }
        previewPid_ = child;
        return PreviewLaunch::Opened;
    }

    void pollClipboard() {
        using C = cloudleaf::clipboard::Result;
        reapPreview();
        if (!clipboardTask_) {
            clipboard_.poll();
            return;
        }
        auto *context = clipboardContext_.get();
        if (context && canUse(*context)) {
            const auto &state = *context->propertyFor(&states_);
            const auto task = cloudleaf_session_task(state.session.get());
            if (task.id == clipboardTask_ && ownsTaskSource(*context, state, task)) {
                const auto result = clipboard_.poll();
                if (result != C::Pending) {
                    const auto taskId = clipboardTask_;
                    const auto text = std::move(clipboardText_);
                    clipboardTask_ = 0;
                    clipboardText_.clear();
                    clipboardContext_ = {};
                    if (result == C::NoProtocol) {
                        const auto launched = openClipboardPreview(taskId, text);
                        const char *notice =
                            launched == PreviewLaunch::Opened
                                ? "当前合成器不支持后台剪贴板，已打开独立预览窗口；请点击「复制译文」"
                            : launched == PreviewLaunch::MissingGui
                                ? "当前合成器不支持后台剪贴板，且缺少云笺 GTK4 预览程序，请手动复制上方译文"
                                : "当前合成器不支持后台剪贴板，无法打开预览窗口，请手动复制上方译文";
                        context->inputPanel().setAuxUp(fx::Text(notice));
                        context->updateUserInterface(fx::UserInterfaceComponent::InputPanel);
                    } else {
                        reportClipboard(*context, result);
                    }
                }
                return;
            }
        }
        clipboard_.cancelPending();
        clipboardTask_ = 0;
        clipboardText_.clear();
        clipboardContext_ = {};
    }

    void clear(fx::InputContext &context, uint32_t event) {
        if (!states_.registered()) {
            return;
        }
        auto *state = context.propertyFor(&states_);
        if (event == CLOUDLEAF_DEACTIVATE) {
            state->active = false;
        }
        if (const auto session = std::move(state->session)) {
            state->englishMode = cloudleaf_session_status(session.get()).mode == 1;
            ++state->epoch;
            cloudleaf_session_bind_context(session.get(), state->document, state->epoch, 1);
            cloudleaf_session_lifecycle(session.get(), event);
            context.statusArea().removeAction(&mode_);
            context.statusArea().removeAction(&toolAction_);
            refresh(context, {});
        }
    }

    fx::Instance &instance_;
    Runtime runtime_;
    fx::SimpleInputContextPropertyFactory<ContextState> states_;
    ModeAction mode_;
    const std::string helper_;
    cloudleaf::clipboard::Clipboard clipboard_;
    uint64_t clipboardTask_ = 0;
    std::string clipboardText_;
    fx::TrackableObjectReference<fx::InputContext> clipboardContext_;
    pid_t previewPid_ = -1;
    fx::SimpleAction toolAction_;
    fx::Menu toolMenu_;
    std::array<ToolAction, 10> tools_;
    uint64_t nextDocument_ = 0;
    std::unique_ptr<fx::HandlerTableEntry<fx::EventHandler>> focusOut_;
    std::unique_ptr<fx::HandlerTableEntry<fx::EventHandler>> capabilityChanged_;
    std::unique_ptr<fx::EventSourceTime> timer_;
};

class Factory final : public fx::AddonFactory {
public:
    fx::AddonInstance *create(fx::AddonManager *manager) override {
        auto *instance = manager->instance();
        return instance ? new CloudleafEngine(*instance, openRuntime()) : nullptr;
    }
};

} // namespace

FCITX_ADDON_FACTORY(Factory)
