// Headless adapter for ES-DE 0b2897d. Compile the upstream translation units
// unchanged. -fno-access-control lets us bypass discovery and inspect the
// resolved maps (including their actual types, not the Rust schema).
#include "ThemeData.h"
#include "Log.h"
#include "Settings.h"
#include "renderers/Renderer.h"
#include "utils/LocalizationUtil.h"
#include "utils/PlatformUtil.h"

#include <cstring>
#include <filesystem>
#include <iostream>

using std::string;
namespace fs = std::filesystem;
using Trigger = ThemeTriggers::TriggerType;

// Supply host inputs without loading a user's preferences, starting SDL or
// initializing a window. Capture the transition settings written by ES-DE.
static std::map<string, string> options;
static std::map<string, int> routes;
string Utils::Localization::sCurrentLocale = "en_US";
void Utils::Platform::emergencyShutdown() { throw std::runtime_error("missing ES-DE resource"); }
Settings::Settings() : mWasChanged(false) {}
Settings *Settings::getInstance() {
    static Settings host;
    return &host;
}
const string &Settings::getString(const string &key) { return options.at(key); }
bool Settings::getBool(const string &) { return false; }
bool Settings::setInt(const string &key, int value) {
    routes[key] = value;
    return true;
}

// Separate fields with NUL. XML cannot contain NUL but can contain tabs,
// newlines, backslashes and any number of adjacent whitespace characters.
static void record(const string &key, const string &value) {
    std::cout << key << '\0' << value << '\0';
}

static string bits(float value) {
    uint32_t word;
    static_assert(sizeof word == sizeof value);
    std::memcpy(&word, &value, sizeof word);
    return std::to_string(word);
}

static void manifest(const ThemeData::ThemeCapability &caps) {
    record("themeName", caps.themeName);
    auto list = [](string key, const auto &values) {
        size_t i = 0;
        for (const auto &value : values)
            record(key + std::to_string(i++), value);
    };
    list("aspect/", caps.aspectRatios);
    list("font/", caps.fontSizes);
    list("language/", caps.languages);
    list("suppress/", caps.suppressedTransitionProfiles);
    auto choice = [](string key, const auto &entry) {
        record(key, entry.name);
        size_t n = 0;
        for (const auto &[locale, label] : entry.labels)
            record(key + "/" + std::to_string(n++) + "/" + locale, label);
    };
    size_t i = 0;
    for (const auto &entry : caps.variants) {
        string key = "variant/" + std::to_string(i++);
        choice(key, entry);
        record(key + "/selectable", std::to_string(entry.selectable));
        for (const auto &[trigger, spec] : entry.overrides) {
            string prefix = key + (trigger == Trigger::NO_MEDIA ? "/noMedia" : "/noVideos");
            record(prefix, spec.first);
            list(prefix + "/", spec.second);
        }
    }
    i = 0;
    for (const auto &entry : caps.colorSchemes)
        choice("scheme/" + std::to_string(i++), entry);
    i = 0;
    for (const auto &entry : caps.transitions) {
        string key = "profile/" + std::to_string(i++);
        choice(key, entry);
        record(key + "/selectable", std::to_string(entry.selectable));
    }
}

static void view(const fs::path &root, const string &name, const ThemeData::ThemeView &view) {
    record("view/" + name, "");
    for (const auto &[id, element] : view.elements) {
        string key = "view/" + name + "/" + id;
        record(key, element.type);
        const auto &schema = ThemeData::sElementMap.at(element.type);
        for (const auto &[field, p] : element.properties) {
            string property = field;
            // ES-DE renames attributed properties, e.g. customBadgeIcon → badge_favorite.
            if (!schema.count(property)) {
                for (const auto &[tag, attr] : ThemeData::sPropertyAttributeMap.at(element.type))
                    if (field.find(attr + "_") == 0)
                        property = tag;
            }
            string value;
            switch (schema.at(property)) {
            case ThemeData::NORMALIZED_PAIR:
                value = "pair:" + bits(p.v.x) + "," + bits(p.v.y);
                break;
            case ThemeData::STRING:
                value = "string:" + p.s;
                break;
            case ThemeData::PATH:
                value =
                    "path:" + fs::path(p.s).lexically_normal().lexically_relative(root).string();
                break;
            case ThemeData::COLOR:
                value = "color:" + std::to_string(p.i);
                break;
            case ThemeData::UNSIGNED_INTEGER:
                value = "uint:" + std::to_string(p.i);
                break;
            case ThemeData::BOOLEAN:
                value = "bool:" + std::to_string(p.b);
                break;
            case ThemeData::FLOAT:
                value = "float:" + bits(p.f);
                break;
            default:
                throw std::runtime_error("unexpected ES-DE property type");
            }
            record(key + "/" + field, value);
        }
    }
}

// Generate an input from the reference schema, not from a Rust allowlist.
// This exercises even properties that no theme in the corpus uses.
static void fixture() {
    std::cout << R"(<theme><view name="system">)";
    for (const auto &[kind, schema] : ThemeData::sElementMap) {
        std::cout << '<' << kind << R"( name="test">)";
        for (const auto &[key, type] : schema) {
            std::cout << '<' << key;
            const auto &attributes = ThemeData::sPropertyAttributeMap[kind];
            if (attributes.count(key))
                std::cout << ' ' << attributes.at(key) << R"(="probe")";
            std::cout << '>';
            switch (type) {
            case ThemeData::NORMALIZED_PAIR:
                std::cout << "-0.125 0.8125";
                break;
            case ThemeData::STRING:
                std::cout << "sample";
                break;
            case ThemeData::PATH:
                std::cout << "./theme.xml";
                break;
            case ThemeData::COLOR:
                std::cout << "abcdef80";
                break;
            case ThemeData::UNSIGNED_INTEGER:
                std::cout << "0x1f";
                break;
            case ThemeData::BOOLEAN:
                std::cout << "true";
                break;
            case ThemeData::FLOAT:
                std::cout << "1.23e-4";
                break;
            default:
                throw std::runtime_error("unsupported fixture type");
            }
            std::cout << "</" << key << '>';
        }
        std::cout << "</" << kind << '>';
    }
    std::cout << "</view></theme>";
}

int main(int argc, char **argv) try {
    if (argc == 2 && string(argv[1]) == "--fixture") {
        fixture();
        return 0;
    }
    if (argc != 12)
        throw std::runtime_error("expected root, system, name, variant, palette, font, language, "
                                 "aspect, ratio, transitions, media");
    const fs::path root = fs::canonical(argv[1]);
    const string system = argv[2];
    options = {{"Theme", "oracle"},           {"ThemeVariant", argv[4]},
               {"ThemeColorScheme", argv[5]}, {"ThemeFontSize", argv[6]},
               {"ThemeLanguage", argv[7]},    {"ThemeAspectRatio", argv[8]},
               {"ThemeTransitions", argv[10]}};
    Renderer::sScreenAspectRatio = std::stof(argv[9]);
    Log::setReportingLevel(LogError);
    const auto caps = ThemeData::parseThemeCapabilities(root.string());
    if (!caps.validTheme)
        throw std::runtime_error("invalid capabilities.xml");
    ThemeData::sThemes.emplace("oracle", ThemeData::Theme{root.string(), caps});
    manifest(caps);
    std::map<string, string> variables;
    for (const auto &[key, value] : std::map<string, string>{
             {"system.theme", system}, {"system.name", system}, {"system.fullName", argv[3]}}) {
        variables[key] = variables[key + ".noCollections"] = value;
        variables[key + ".autoCollections"] = variables[key + ".customCollections"] = "\b";
    }
    ThemeData theme;
    auto entry = root / system / "theme.xml";
    if (!fs::exists(entry))
        entry = root / "theme.xml";
    theme.loadFile(variables, entry.string(), Trigger::NONE, false);
    record("selected/variant", theme.mSelectedVariant);
    record("selected/scheme", theme.mSelectedColorScheme);
    record("selected/font", theme.mSelectedFontSize);
    record("selected/language", ThemeData::sThemeLanguage);
    record("selected/aspect", ThemeData::sSelectedAspectRatio);
    record("selected/match", std::to_string(ThemeData::sAspectRatioMatch));
    ThemeData::setThemeTransitions();
    for (const auto &[name, state] : routes)
        record(name, std::to_string(state));
    // Retroflux retains the normal system and shared views; ask ES-DE
    // for the replacement gamelist using the empty-library trigger.
    string gamelist = theme.mSelectedVariant;
    if (string(argv[11]) == "empty") {
        const auto overrides = theme.getCurrentThemeSelectedVariantOverrides();
        const auto trigger =
            overrides.count(Trigger::NO_MEDIA) ? Trigger::NO_MEDIA : Trigger::NO_VIDEOS;
        if (overrides.count(trigger)) {
            ThemeData replacement;
            replacement.loadFile(variables, entry.string(), trigger, false);
            gamelist = replacement.mOverrideVariant;
            theme.mViews.erase("gamelist");
            if (replacement.hasView("gamelist"))
                theme.mViews["gamelist"] = replacement.getViewElements("gamelist");
        }
    }
    record("selected/gamelist", gamelist);
    for (const auto &[name, elements] : theme.mViews)
        view(root, name, elements);
    return 0;
} catch (const std::exception &error) {
    std::cerr << "ES-DE oracle: " << error.what() << '\n';
    return 1;
}
