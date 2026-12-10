#include <fcitx/action.h>
#include <fcitx-utils/event.h>
#include <fcitx/addonfactory.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputmethodengine.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <fcitx/menu.h>
#include <fcitx/statusarea.h>
#include <fcitx/surroundingtext.h>

#include <dlfcn.h>

#include <algorithm>
#include <chrono>
#include <functional>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>

namespace {

namespace fx = fcitx;

void require(bool condition, const char *message) {
    if (!condition) {
        throw std::runtime_error(message);
    }
}

class ReplayContext final : public fx::InputContext {
public:
    explicit ReplayContext(fx::InputContextManager &manager) : InputContext(manager, "cloudleaf-replay") {
        created();
        setCapabilityFlags(fx::CapabilityFlag::Preedit);
    }
    ~ReplayContext() override { destroy(); }
    const char *frontend() const override { return "cloudleaf-replay"; }

    std::string marked;
    std::vector<std::string> deliveries;
    std::function<void()> afterDelivery;

protected:
    void commitStringImpl(const std::string &text) override {
        deliveries.push_back(text);
        if (afterDelivery) {
            afterDelivery();
        }
    }
    void deleteSurroundingTextImpl(int, unsigned int) override {
        throw std::runtime_error("replay context received unexpected surrounding text deletion");
    }
    void forwardKeyImpl(const fx::ForwardKeyEvent &) override {}
    void updatePreeditImpl() override { marked = inputPanel().clientPreedit().toString(); }
};

bool key(fx::InputMethodEngineV2 &engine, const fx::InputMethodEntry &entry,
         ReplayContext &client, fx::KeySym symbol) {
    fx::KeyEvent event(&client, fx::Key(symbol));
    engine.keyEvent(entry, event);
    return event.accepted() && event.filtered();
}

void nihao(fx::InputMethodEngineV2 &engine, const fx::InputMethodEntry &entry, ReplayContext &client) {
    for (const auto sym : { FcitxKey_n, FcitxKey_i, FcitxKey_h, FcitxKey_a, FcitxKey_o }) {
        require(key(engine, entry, client, sym), "pinyin key was not handled");
    }
}

void verifyClipboard(fx::InputMethodEngineV2 &engine, const fx::InputMethodEntry &entry,
                     ReplayContext &client, fx::Instance &instance) {
    client.setCapabilityFlags({fx::CapabilityFlag::Preedit, fx::CapabilityFlag::SurroundingText});
    client.focusIn();
    fx::InputContextEvent active(&client, fx::EventType::InputContextInputMethodActivated);
    engine.activate(entry, active);
    const auto actions = client.statusArea().actions(fx::StatusGroup::InputMethod);
    const auto mode = std::find_if(actions.begin(), actions.end(),
        [](const fx::Action *action) { return action->name() == "cloudleaf.mode"; });
    require(mode != actions.end(), "missing production resource status");
    const auto tools = std::find_if(actions.begin(), actions.end(),
        [](const fx::Action *action) { return action->name() == "cloudleaf.tools"; });
    require(tools != actions.end() && (*tools)->menu(), "missing clipboard tools");
    const auto menu = (*tools)->menu()->actions();
    const auto findAction = [&](const char *name) {
        const auto found = std::find_if(menu.begin(), menu.end(), [&](const auto *action) {
            return action->name() == name;
        });
        require(found != menu.end(), "expected tools action missing");
        return *found;
    };
    auto *define = findAction("cloudleaf.tool.3");
    auto *copy = findAction("cloudleaf.tool.9");
    const auto source = [&](const char *text) {
        client.surroundingText().setText(text, 8, 0);
        client.updateSurroundingText();
    };
    const auto success = [&] { return client.inputPanel().auxUp().toString() == "已复制到系统剪贴板"; };
    const auto ready = [&] {
        return client.inputPanel().auxDown().toString().find("隔离释义") != std::string::npos;
    };
    enum Stage { ActiveResource, FirstResult, Copied, Stale, SecondResult, Sensitive, Done } stage = ActiveResource;
    using Clock = std::chrono::steady_clock;
    auto deadline = Clock::now() + std::chrono::seconds(20);
    std::exception_ptr failure;
    const auto advance = [&](Stage next, std::chrono::milliseconds duration) {
        stage = next;
        deadline = Clock::now() + duration;
    };
    // sd-event 只能运行至一次 exit，所有带超时的回放阶段共用真实事件循环。
    auto timer = instance.eventLoop().addTimeEvent(CLOCK_MONOTONIC, fx::now(CLOCK_MONOTONIC) + 10000, 0,
        [&](fx::EventSourceTime *tick, uint64_t) {
            try {
                const bool expired = Clock::now() >= deadline;
                switch (stage) {
                case ActiveResource:
                    if ((*mode)->longText(&client).find("03891e9e7540") != std::string::npos) {
                        source("original");
                        define->activate(&client);
                        advance(FirstResult, std::chrono::seconds(5));
                    } else {
                        require(!expired, "clipboard replay did not load the approved dictionary");
                    }
                    break;
                case FirstResult:
                case SecondResult:
                    if (ready()) {
                        if (stage == FirstResult) {
                            copy->activate(&client);
                            advance(Copied, std::chrono::seconds(5));
                        } else {
                            client.setCapabilityFlags(fx::CapabilityFlag::Password);
                            copy->activate(&client);
                            advance(Sensitive, std::chrono::milliseconds(550));
                        }
                    } else {
                        if (expired) {
                            throw std::runtime_error("clipboard fixture result not displayed: " +
                                client.inputPanel().auxUp().toString());
                        }
                    }
                    break;
                case Copied:
                    if (success()) {
                        std::cout << "clipboard-ready" << std::endl;
                        std::string verified;
                        require(static_cast<bool>(std::getline(std::cin, verified)) && verified == "ok",
                                "X11 clipboard readback missing");
                        source("changed!");
                        copy->activate(&client);
                        advance(Stale, std::chrono::milliseconds(550));
                    } else {
                        require(!expired, "clipboard ownership not established");
                    }
                    break;
                case Stale:
                    require(client.inputPanel().auxUp().toString() != "正在复制到系统剪贴板",
                            "old selection copied after application changed the surrounding text");
                    if (expired) {
                        define->activate(&client);
                        advance(SecondResult, std::chrono::seconds(5));
                    }
                    break;
                case Sensitive:
                    require(!success(), "sensitive context copied a stale result");
                    if (expired) {
                        stage = Done;
                        instance.eventLoop().exit();
                    }
                    break;
                case Done:
                    break;
                }
            } catch (...) {
                failure = std::current_exception();
                instance.eventLoop().exit();
            }
            if (stage != Done && !failure) {
                tick->setNextInterval(20000);
                tick->setOneShot();
            }
            return true;
        });
    instance.eventLoop().exec();
    if (failure) {
        std::rethrow_exception(failure);
    }
    require(stage == Done, "clipboard event loop stopped early");
    require(client.deliveries.empty(), "clipboard action altered application text");
    std::cout << "Fcitx clipboard menu replay passed: actual X11 result, changed selection, sensitive context\n";
}

void requireActiveResource(fx::Action &action, ReplayContext &client, fx::Instance &instance) {
    constexpr auto timeout = std::chrono::seconds(20);
    const auto deadline = std::chrono::steady_clock::now() + timeout;
    auto timer = instance.eventLoop().addTimeEvent(CLOCK_MONOTONIC, fx::now(CLOCK_MONOTONIC) + 10000, 0,
        [&](fx::EventSourceTime *source, uint64_t) {
            if (action.longText(&client).find("03891e9e7540") != std::string::npos ||
                std::chrono::steady_clock::now() >= deadline) {
                instance.eventLoop().exit();
            } else {
                source->setNextInterval(200000);
                source->setOneShot();
            }
            return true;
        });
    instance.eventLoop().exec();
    require(action.longText(&client).find("03891e9e7540") != std::string::npos, "approved CC-CEDICT did not reach Fcitx");
}

void verify(fx::InputMethodEngineV2 &engine, const fx::InputMethodEntry &entry,
            ReplayContext &first, ReplayContext &other, fx::Instance &instance) {
    first.focusIn();
    fx::InputContextEvent active(&first, fx::EventType::InputContextInputMethodActivated);
    engine.activate(entry, active);
    auto modeFor = [](ReplayContext &client) {
        const auto actions = client.statusArea().actions(fx::StatusGroup::InputMethod);
        const auto mode = std::find_if(actions.begin(), actions.end(),
            [](const fx::Action *action) { return action->name() == "cloudleaf.mode"; });
        require(mode != actions.end(), "missing status action");
        return *mode;
    };
    auto *firstMode = modeFor(first);
    require(firstMode->shortText(&first) == "中", "missing Chinese status action");
    requireActiveResource(*firstMode, first, instance);
    nihao(engine, entry, first);
    require(first.marked == "nihao", "client received wrong preedit");
    auto candidatePage = first.inputPanel().candidateList();
    require(candidatePage && candidatePage->size() > 0, "core did not publish native candidates");
    require(candidatePage->candidate(0).text().toString().find("你好") == 0, "missing expected candidate");
    first.afterDelivery = [&] { first.focusOut(); other.focusIn(); };
    candidatePage->candidate(0).select(&first);
    require(first.deliveries == std::vector<std::string>{"你好"}, "candidate delivery was not exactly once");
    candidatePage->candidate(0).select(&other);
    candidatePage->candidate(0).select(&first);
    require(first.deliveries.size() == 1 && other.deliveries.empty(), "old candidate reached another delivery");
    first.afterDelivery = {};

    fx::InputContextEvent otherActive(&other, fx::EventType::InputContextInputMethodActivated);
    engine.activate(entry, otherActive);
    nihao(engine, entry, other);
    const auto actions = other.statusArea().actions(fx::StatusGroup::InputMethod);
    const auto tools = std::find_if(actions.begin(), actions.end(),
        [](const fx::Action *action) { return action->name() == "cloudleaf.tools"; });
    require(tools != actions.end() && (*tools)->menu(), "missing native tools menu");
    const auto menu = (*tools)->menu()->actions();
    const auto original = std::find_if(menu.begin(), menu.end(),
        [](const fx::Action *action) { return action->name() == "cloudleaf.tool.6"; });
    require(original != menu.end(), "missing explicit original action");
    (*original)->activate(&other);
    require(other.deliveries == std::vector<std::string>{"nihao"}, "literal commit was changed");

    auto *mode = modeFor(other);
    mode->activate(&other);
    require(mode->shortText(&other) == "英" && !key(engine, entry, other, FcitxKey_n), "English did not pass through");
    mode->activate(&other);
    require(mode->shortText(&other) == "中", "Chinese mode did not resume");
    nihao(engine, entry, other);
    auto privatePage = other.inputPanel().candidateList();
    require(privatePage && privatePage->size() > 0, "missing preexisting candidate page");
    other.setCapabilityFlags(fx::CapabilityFlag::Password);
    require(!key(engine, entry, other, FcitxKey_n), "password input was captured");
    privatePage->candidate(0).select(&other);
    require(other.deliveries.size() == 1, "password context received a stale candidate");
}

} // namespace

int main(int argc, char *argv[]) {
    try {
        require(argc == 2 || (argc == 3 && std::string(argv[2]) == "--clipboard"), "expected one exact plugin path");
        const auto close = [](void *library) { dlclose(library); };
        std::unique_ptr<void, decltype(close)> library(dlopen(argv[1], RTLD_LOCAL | RTLD_NOW), close);
        if (!library) {
            throw std::runtime_error(dlerror());
        }
        const auto factory = reinterpret_cast<fx::AddonFactory *(*)()>(
            dlsym(library.get(), "fcitx_addon_factory_instance"));
        require(factory != nullptr, "plugin factory export unavailable");
        char program[] = "cloudleaf-fcitx-replay";
        char disable[] = "--disable=all";
        char *arguments[]{program, disable, nullptr};
        fx::Instance instance(2, arguments);
        require(instance.initialized(), "Fcitx instance was not initialized");
        instance.initialize();
        std::unique_ptr<fx::AddonInstance> addon(factory()->create(&instance.addonManager()));
        auto *engine = dynamic_cast<fx::InputMethodEngineV2 *>(addon.get());
        require(engine != nullptr, "factory did not return input engine");
        const fx::InputMethodEntry entry("cloudleaf", "云笺", "zh_CN", "cloudleaf");
        ReplayContext first(instance.inputContextManager());
        ReplayContext other(instance.inputContextManager());
        if (argc == 3) {
            verifyClipboard(*engine, entry, first, instance);
        } else {
            verify(*engine, entry, first, other, instance);
            std::cout << "Fcitx plugin replay passed: preedit, Chinese candidate, raw return, two contexts, "
                         "reentrant focus, English passthrough, sensitive context\n";
        }
    } catch (const std::exception &error) {
        std::cerr << error.what() << '\n';
        return 1;
    }
}
