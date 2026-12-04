#include "cloudleaf_native.h"

#include <fcitx/addonfactory.h>
#include <fcitx/addonmanager.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputcontextmanager.h>
#include <fcitx/inputmethodengine.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>

#include <algorithm>
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

namespace {

namespace fx = fcitx;
using Session = std::shared_ptr<CloudleafSession>;

std::string copyText(CloudleafText text) {
    if (text.length == 0) {
        return {};
    }
    return {reinterpret_cast<const char *>(text.bytes), text.length};
}

bool canUse(const fx::InputContext &context) {
    const auto flags = context.capabilityFlags();
    return context.hasFocus() &&
           !flags.testAny(fx::CapabilityFlag::PasswordOrSensitive) &&
           !flags.test(fx::CapabilityFlag::Disable);
}

void refresh(fx::InputContext &context, const Session &session);

void deliver(fx::InputContext &context, const Session &session) {
    // Fcitx 只交付到前端，没有目标应用的 Applied 回执。
    const auto text = copyText(cloudleaf_session_take_unknown(session.get()));
    const auto target = context.watch();
    const auto revision = cloudleaf_session_frame(session.get()).revision;
    if (!text.empty() && canUse(context)) {
        context.commitString(text);
    }
    if (auto *current = target.get(); current && canUse(*current) &&
        cloudleaf_session_frame(session.get()).revision == revision) {
        refresh(*current, session);
    }
}

class Candidate final : public fx::CandidateWord {
public:
    Candidate(std::string text, const Session &session, fx::InputContext &context,
              uint64_t revision, size_t index)
        : fx::CandidateWord(fx::Text(std::move(text))), session_(session),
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
            auto text = copyText(cloudleaf_session_candidate(session.get(), frame.revision, index));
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
    }
    const auto target = context.watch();
    context.updatePreedit();
    if (auto *current = target.get()) {
        current->updateUserInterface(fx::UserInterfaceComponent::InputPanel);
    }
}

struct ContextState final : fx::InputContextProperty {
    Session session;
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
    explicit CloudleafEngine(fx::Instance &instance) : instance_(instance) {
        if (!instance.inputContextManager().registerProperty("cloudleaf.context", &states_)) {
            return;
        }
        focusOut_ = instance.watchEvent(fx::EventType::InputContextFocusOut,
            fx::EventWatcherPhase::PreInputMethod, [this](fx::Event &event) {
                auto *context = static_cast<fx::FocusOutEvent &>(event).inputContext();
                clear(*context, CLOUDLEAF_FOCUS_LOST);
            });
    }

    ~CloudleafEngine() override {
        focusOut_.reset();
        if (states_.registered()) {
            instance_.inputContextManager().foreach([this](fx::InputContext *context) {
                auto *state = context->propertyFor(&states_);
                if (state->session) {
                    context->inputPanel().reset();
                    state->session.reset();
                }
                return true;
            });
        }
    }

    void activate(const fx::InputMethodEntry &, fx::InputContextEvent &event) override {
        auto *context = event.inputContext();
        if (!states_.registered() || !canUse(*context)) {
            return;
        }
        auto *state = context->propertyFor(&states_);
        if (!state->session) {
            if (auto *session = cloudleaf_session_new()) {
                state->session = Session(session, cloudleaf_session_free);
            }
        }
        cloudleaf_session_lifecycle(state->session.get(), CLOUDLEAF_ACTIVATE);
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
        const auto session = context->propertyFor(&states_)->session;
        const auto key = normalize(event.key());
        if (session && key && cloudleaf_session_key(session.get(), key->kind, key->scalar)) {
            event.filterAndAccept();
            deliver(*context, session);
        }
    }

private:
    void clear(fx::InputContext &context, uint32_t event) {
        if (!states_.registered()) {
            return;
        }
        auto *state = context.propertyFor(&states_);
        if (const auto session = state->session) {
            cloudleaf_session_lifecycle(session.get(), event);
            if (event == CLOUDLEAF_DEACTIVATE) {
                state->session.reset();
            }
            refresh(context, {});
        }
    }

    fx::Instance &instance_;
    fx::SimpleInputContextPropertyFactory<ContextState> states_;
    std::unique_ptr<fx::HandlerTableEntry<fx::EventHandler>> focusOut_;
};

class Factory final : public fx::AddonFactory {
public:
    fx::AddonInstance *create(fx::AddonManager *manager) override {
        auto *instance = manager->instance();
        return instance ? new CloudleafEngine(*instance) : nullptr;
    }
};

} // namespace

FCITX_ADDON_FACTORY(Factory)
