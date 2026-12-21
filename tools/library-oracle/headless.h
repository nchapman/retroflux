// FileData.cpp includes the entire view (FreeImage, video, etc.) for one
// cursor call in discarded play-tracking code. Only its declaration is needed.
#define ES_APP_VIEWS_GAMELIST_VIEW_H
class FileData;
class GamelistView {
public:
    FileData *getCursor();
};
