#include "cloudleaf_native.h"

#include <fcitx-utils/event.h>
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
#include <cstdlib>
#include <filesystem>
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>
#include <dlfcn.h>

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
            panel.setAuxUp(fx::Text(provider.empty() ? message : provider + " · " + message));
            panel.setAuxDown(fx::Text(source.empty() || result.empty() ? result : source + "\n" + result));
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
};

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
          tools_{{{*this, CandidateTranslation, "翻译当前候选为英文"},
                  {*this, SelectedTranslation, "预览所选英文的中文译文"},
                  {*this, CandidateDefinition, "查看当前候选的释义"},
                  {*this, SelectedDefinition, "查询所选词语"},
                  {*this, Confirm, "确认翻译"},
                  {*this, KeepOriginal, "保留原文并关闭"},
                  {*this, CommitOriginal, "提交输入原文"}}} {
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
        const auto key = normalize(event.key());
        if (session && key && cloudleaf_session_key(session.get(), key->kind, key->scalar)) {
            event.filterAndAccept();
            deliver(*context, session);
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
        const auto snapshot = cloudleaf_session_status(state.session.get());
        if (snapshot.mode == 1) {
            cloudleaf_session_mode(state.session.get(), 0);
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
        } else if (tool == CommitOriginal) {
            const auto frame = cloudleaf_session_frame(session.get());
            if (cloudleaf_session_literal(session.get(), frame.revision)) {
                deliver(*context, session);
            }
            return;
        } else {
            std::string original;
            if (tool == SelectedTranslation || tool == SelectedDefinition) {
                const auto &source = context->surroundingText();
                const auto span = std::max(source.cursor(), source.anchor()) - std::min(source.cursor(), source.anchor());
                if (!context->capabilityFlags().test(fx::CapabilityFlag::SurroundingText) ||
                    !source.isValid() || span == 0 || span > 4096) {
                    context->inputPanel().setAuxUp(fx::Text("请在支持读取选区的应用中选中一段文字"));
                    context->updateUserInterface(fx::UserInterfaceComponent::InputPanel);
                    return;
                }
                original = source.selectedText();
                state.selectionCursor = source.cursor();
                state.selectionAnchor = source.anchor();
            }
            if (!cloudleaf_session_start_task(session.get(), tool, pathText(helper_), pathText(original))) {
                context->inputPanel().setAuxUp(fx::Text("无法启动任务，请检查候选、释义开关或翻译组件"));
                context->updateUserInterface(fx::UserInterfaceComponent::InputPanel);
                return;
            }
        }
        refresh(*context, session);
    }

    void toggleMode(fx::InputContext *context) {
        if (!context || !canUse(*context) || !states_.registered()) {
            return;
        }
        const auto session = context->propertyFor(&states_)->session;
        if (session && cloudleaf_session_mode(session.get(), status(context).mode == 0)) {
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
                if (task.id && (task.kind == SelectedTranslation || task.kind == SelectedDefinition)) {
                    const auto &selection = context->surroundingText();
                    if (!selection.isValid() || state.selectionAnchor != selection.anchor() ||
                        state.selectionCursor != selection.cursor() ||
                        (task.original.length && selection.selectedText() != copyText(task.original))) {
                        cloudleaf_session_cancel_task(session.get());
                        task = cloudleaf_session_task(session.get());
                    }
                }
                if (state.visibleTask != task.id || state.visibleTaskState != task.state) {
                    state.visibleTask = task.id;
                    state.visibleTaskState = task.state;
                    refresh(*context, session);
                }
            }
            return true;
        });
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
    fx::SimpleAction toolAction_;
    fx::Menu toolMenu_;
    std::array<ToolAction, 7> tools_;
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
