// ES-DE 0b2897d. Supply one empty non-arcade system and an explicit gamelist
// instead of starting system discovery, loading themes or reading preferences.
#include "FileData.h"
#include "GamelistFileParser.h"
#include "Log.h"
#include "MameNames.h"
#include "resources/TextureDataManager.h"
#include "utils/LocalizationUtil.h"

#include <iostream>

using std::string;
// Window headers declare a static manager. Never start its texture thread.
TextureDataManager::TextureDataManager() = default;
TextureLoader::~TextureLoader() = default;

static string gamelist;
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
bool Settings::getBool(const string &) { return false; }
MameNames &MameNames::getInstance() { throw std::runtime_error("unexpected arcade system"); }
SystemData::SystemData(const string &name, const string &, const string &, SystemEnvironmentData *env,
                       const string &, bool, bool)
    : mName(name), mEnvData(env), mIsCustomCollectionSystem(false), mFlattenFolders(false) {
    mRootFolder = new FileData(FOLDER, env->mStartPath, env, this);
}
SystemData::~SystemData() { delete mRootFolder; }
string SystemData::getGamelistPath(bool) const { return gamelist; }

// XML values and paths can contain whitespace but never NUL.
static void record(const string &path, const string &field, const string &value) {
    std::cout << path << '\0' << field << '\0' << value << '\0';
}

int main(int argc, char **argv) {
    if (argc != 3)
        return 2;
    gamelist = argv[2];
    Log::setReportingLevel(LogError);
    SystemEnvironmentData env;
    env.mStartPath = argv[1];
    env.mSearchExtensions = {".nes"};
    SystemData system("nes", "", "", &env, "");
    GamelistFileParser::parseGamelist(&system);
    for (auto file : system.getRootFolder()->getChildrenRecursive()) {
        const auto &path = file->getPath();
        for (const auto &field : file->metadata.getMDD())
            record(path, field.key, file->metadata.get(field.key));
        if (file->getType() != GAME)
            continue;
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
