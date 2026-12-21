// ES-DE 0b2897d. Host selected non-arcade systems without loading themes,
// starting the UI or reading preferences.
#include "FileSorts.h"
#include "GamelistFileParser.h"
#include "Log.h"
#include "MameNames.h"
#include "UIModeController.h"
#include "resources/TextureDataManager.h"
#include "utils/FileSystemUtil.h"
#include "utils/LocalizationUtil.h"
#include "utils/StringUtil.h"

#include <iostream>
#include <pugixml.hpp>

#include "discovery.inc"

using std::string;
// Window headers declare a static manager. Never start its texture thread.
TextureDataManager::TextureDataManager() = default;
TextureLoader::~TextureLoader() = default;

UIModeController::UIModeController() noexcept = default;
UIModeController *UIModeController::getInstance() {
    static UIModeController host;
    return &host;
}
bool UIModeController::isUIModeKid() { return false; }

string Utils::Localization::sCurrentLocale = "en_US";
Settings::Settings() : mWasChanged(false) {}
Settings *Settings::getInstance() {
    static Settings host;
    return &host;
}
const string &Settings::getString(const string &key) {
    static const string empty;
    if (key != "MediaDirectory")
        throw std::runtime_error(key);
    return empty;
}
bool Settings::getBool(const string &key) { return key == "FoldersOnTop"; }
MameNames &MameNames::getInstance() { throw std::runtime_error("unexpected arcade system"); }
SystemData::SystemData(const string &name, const string &, const string &, SystemEnvironmentData *env,
                       const string &, bool, bool)
    : mName(name), mEnvData(env), mSymlinkMaxDepthReached(false), mIsCollectionSystem(false),
      mIsCustomCollectionSystem(false), mIsGroupedCustomCollectionSystem(false), mFlattenFolders(false) {
    mRootFolder = new FileData(FOLDER, env->mStartPath, env, this);
    if (populateFolder(mRootFolder))
        GamelistFileParser::parseGamelist(this);
}
SystemData::~SystemData() { delete mRootFolder; }

// XML values and paths can contain whitespace but never NUL.
static void record(const string &path, const string &field, const string &value) {
    std::cout << path << '\0' << field << '\0' << value << '\0';
}

// getChildrenRecursive walks a filename map, not the sorted view.
static void dump(FileData *folder) {
    for (auto file : folder->getChildren()) {
        const auto &path = file->getPath();
        record(path, "type", file->getType() == GAME ? "game" : "folder");
        for (const auto &field : file->metadata.getMDD())
            record(path, field.key, file->metadata.get(field.key));
        record(path, "flag/favorite", file->getFavorite() ? "true" : "false");
        record(path, "flag/hidden", file->getHidden() ? "true" : "false");
        record(path, "flag/kidgame", file->getKidgame() ? "true" : "false");
        record(path, "flag/nomultiscrape", file->getExcludeFromScraper() ? "true" : "false");
        record(path, "media/image", file->getImagePath());
        if (file->getType() != GAME) {
            dump(file);
            continue;
        }
        record(path, "count", file->getCountAsGame() ? "true" : "false");
        record(path, "sort", file->getSortName());
        record(path, "media/cover", file->getCoverPath());
        record(path, "media/backcover", file->getBackCoverPath());
        record(path, "media/3dbox", file->get3DBoxPath());
        record(path, "media/fanart", file->getFanArtPath());
        record(path, "media/marquee", file->getMarqueePath());
        record(path, "media/physicalmedia", file->getPhysicalMediaPath());
        record(path, "media/miximage", file->getMiximagePath());
        record(path, "media/screenshot", file->getScreenshotPath());
        record(path, "media/titlescreen", file->getTitleScreenPath());
        record(path, "media/custom", file->getCustomImagePath());
        record(path, "media/video", file->getVideoPath());
        record(path, "media/manual", file->getManualPath());
    }
}

int main(int argc, char **argv) {
    pugi::xml_document systems;
    if (argc != 4 || !systems.load_file(argv[1]))
        return 2;
    Log::setReportingLevel(LogError);
    const string id = argv[2];
    for (auto system : systems.child("systemList").children("system")) {
        if (system.child_value("name") != id)
            continue;
        SystemEnvironmentData env;
        env.mStartPath = argv[3];
        env.mSearchExtensions = readList(system.child_value("extension"));
        SystemData host(id, "", "", &env, "");
        auto root = host.getRootFolder();
        std::pair<unsigned int, unsigned int> counts {};
        root->sort(FileSorts::compareName, counts);
        record(env.mStartPath, "games", std::to_string(counts.first));
        record(env.mStartPath, "favorites", std::to_string(counts.second));
        dump(root);
        return 0;
    }
    return 3;
}
