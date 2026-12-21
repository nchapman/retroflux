//! ES-DE 0b2897d, ThemeData.cpp:148–649. Group the public XML vocabulary by
//! value type within each component. The first property of each component
//! counts too (472 total). No property in this revision uses NORMALIZED_RECT.

#[derive(Clone, Copy, Debug)]
pub(crate) enum Type {
    Pair,
    String,
    Color,
    Path,
    Float,
    Bool,
    Uint,
}

pub(crate) fn attribute(tag: &str, property: &str) -> Option<&'static str> {
    match (tag, property) {
        ("badges", "customBadgeIcon") => Some("badge"),
        ("badges", "customControllerIcon") => Some("controller"),
        ("helpsystem", "customButtonIcon") => Some("button"),
        ("systemstatus", "customIcon") => Some("icon"),
        _ => None,
    }
}

pub(crate) fn properties(tag: &str) -> Option<fn(&str) -> Option<Type>> {
    use Type::*;
    Some(match tag {
        "carousel" => |key| match key {
            "imageCropPos"
            | "itemLinearScale"
            | "itemLinearSpacing"
            | "itemRotationOrigin"
            | "itemSize"
            | "origin"
            | "pos"
            | "selectedItemMargins"
            | "selectedItemOffset"
            | "size" => Some(Pair),
            "gradientType"
            | "imageFit"
            | "imageGradientType"
            | "imageInterpolation"
            | "imageSelectedGradientType"
            | "imageType"
            | "itemHorizontalAlignment"
            | "itemStacking"
            | "itemTransitions"
            | "itemVerticalAlignment"
            | "letterCase"
            | "letterCaseAutoCollections"
            | "letterCaseCustomCollections"
            | "letterCaseSystemNameSuffix"
            | "text"
            | "type"
            | "wheelHorizontalAlignment"
            | "wheelVerticalAlignment" => Some(String),
            "color"
            | "colorEnd"
            | "imageColor"
            | "imageColorEnd"
            | "imageSelectedColor"
            | "imageSelectedColorEnd"
            | "textBackgroundColor"
            | "textColor"
            | "textSelectedBackgroundColor"
            | "textSelectedColor" => Some(Color),
            "defaultFolderImage" | "defaultImage" | "fontPath" | "staticImage" => Some(Path),
            "fontSize"
            | "horizontalOffset"
            | "imageBrightness"
            | "imageCornerRadius"
            | "imageSaturation"
            | "itemAxisRotation"
            | "itemDiagonalOffset"
            | "itemRotation"
            | "itemScale"
            | "lineSpacing"
            | "maxItemCount"
            | "reflectionsFalloff"
            | "reflectionsOpacity"
            | "textBackgroundCornerRadius"
            | "textHorizontalScrollDelay"
            | "textHorizontalScrollGap"
            | "textHorizontalScrollSpeed"
            | "textRelativeScale"
            | "unfocusedItemDimming"
            | "unfocusedItemOpacity"
            | "unfocusedItemSaturation"
            | "verticalOffset"
            | "zIndex" => Some(Float),
            "fadeAbovePrimary"
            | "fastScrolling"
            | "itemAxisHorizontal"
            | "reflections"
            | "systemNameSuffix"
            | "textHorizontalScrolling" => Some(Bool),
            "itemsAfterCenter" | "itemsBeforeCenter" => Some(Uint),
            _ => None,
        },
        "grid" => |key| match key {
            "imageCropPos" | "itemSize" | "itemSpacing" | "origin" | "pos" | "size" => Some(Pair),
            "backgroundGradientType"
            | "imageFit"
            | "imageGradientType"
            | "imageInterpolation"
            | "imageSelectedGradientType"
            | "imageType"
            | "itemTransitions"
            | "letterCase"
            | "letterCaseAutoCollections"
            | "letterCaseCustomCollections"
            | "letterCaseSystemNameSuffix"
            | "rowTransitions"
            | "selectorGradientType"
            | "selectorLayer"
            | "text" => Some(String),
            "backgroundColor"
            | "backgroundColorEnd"
            | "imageColor"
            | "imageColorEnd"
            | "imageSelectedColor"
            | "imageSelectedColorEnd"
            | "selectorColor"
            | "selectorColorEnd"
            | "textBackgroundColor"
            | "textColor"
            | "textSelectedBackgroundColor"
            | "textSelectedColor" => Some(Color),
            "backgroundImage" | "defaultFolderImage" | "defaultImage" | "fontPath"
            | "selectorImage" | "staticImage" => Some(Path),
            "backgroundCornerRadius"
            | "backgroundRelativeScale"
            | "fontSize"
            | "imageBrightness"
            | "imageCornerRadius"
            | "imageRelativeScale"
            | "imageSaturation"
            | "itemScale"
            | "lineSpacing"
            | "selectorCornerRadius"
            | "selectorRelativeScale"
            | "textBackgroundCornerRadius"
            | "textHorizontalScrollDelay"
            | "textHorizontalScrollGap"
            | "textHorizontalScrollSpeed"
            | "textRelativeScale"
            | "unfocusedItemDimming"
            | "unfocusedItemOpacity"
            | "unfocusedItemSaturation"
            | "zIndex" => Some(Float),
            "fadeAbovePrimary"
            | "fractionalRows"
            | "scaleInwards"
            | "systemNameSuffix"
            | "textHorizontalScrolling" => Some(Bool),
            _ => None,
        },
        "textlist" => |key| match key {
            "origin" | "pos" | "selectedBackgroundMargins" | "size" => Some(Pair),
            "collectionIndicators"
            | "horizontalAlignment"
            | "indicators"
            | "letterCase"
            | "letterCaseAutoCollections"
            | "letterCaseCustomCollections"
            | "letterCaseSystemNameSuffix"
            | "selectorGradientType" => Some(String),
            "primaryColor"
            | "secondaryColor"
            | "selectedBackgroundColor"
            | "selectedColor"
            | "selectedSecondaryBackgroundColor"
            | "selectedSecondaryColor"
            | "selectorColor"
            | "selectorColorEnd" => Some(Color),
            "fontPath" | "selectorImagePath" => Some(Path),
            "fontSize"
            | "horizontalMargin"
            | "lineSpacing"
            | "selectedBackgroundCornerRadius"
            | "selectorHeight"
            | "selectorHorizontalOffset"
            | "selectorVerticalOffset"
            | "selectorWidth"
            | "textHorizontalScrollDelay"
            | "textHorizontalScrollGap"
            | "textHorizontalScrollSpeed"
            | "zIndex" => Some(Float),
            "fadeAbovePrimary"
            | "selectorImageTile"
            | "systemNameSuffix"
            | "textHorizontalScrolling" => Some(Bool),
            _ => None,
        },
        "image" => |key| match key {
            "cropPos" | "cropSize" | "maxSize" | "origin" | "pos" | "rotationOrigin" | "size"
            | "tileSize" => Some(Pair),
            "gameselector"
            | "gradientType"
            | "imageType"
            | "interpolation"
            | "stationary"
            | "tileHorizontalAlignment"
            | "tileVerticalAlignment" => Some(String),
            "color" | "colorEnd" => Some(Color),
            "default" | "gameOverridePath" | "path" => Some(Path),
            "brightness" | "cornerRadius" | "opacity" | "rotation" | "saturation"
            | "scaleFactor" | "zIndex" => Some(Float),
            "flipHorizontal"
            | "flipVertical"
            | "metadataElement"
            | "mipmap"
            | "renderDuringTransitions"
            | "scrollFadeIn"
            | "tile"
            | "visible" => Some(Bool),
            "gameselectorEntry" => Some(Uint),
            _ => None,
        },
        "video" => |key| match key {
            "cropPos" | "cropSize" | "imageCropPos" | "imageCropSize" | "imageMaxSize"
            | "imageSize" | "maxSize" | "origin" | "pillarboxThreshold" | "pos"
            | "rotationOrigin" | "size" => Some(Pair),
            "fadeInType" | "gameselector" | "gradientType" | "imageType" | "interpolation"
            | "onIterationsDone" | "stationary" => Some(String),
            "color" | "colorEnd" => Some(Color),
            "default" | "defaultImage" | "path" => Some(Path),
            "brightness" | "delay" | "fadeInTime" | "imageCornerRadius" | "opacity"
            | "rotation" | "saturation" | "videoCornerRadius" | "zIndex" => Some(Float),
            "audio" | "metadataElement" | "pillarboxes" | "scanlines" | "scrollFadeIn"
            | "visible" => Some(Bool),
            "gameselectorEntry" | "iterationCount" => Some(Uint),
            _ => None,
        },
        "animation" => |key| match key {
            "maxSize" | "origin" | "pos" | "rotationOrigin" | "size" => Some(Pair),
            "direction" | "gradientType" | "interpolation" | "stationary" => Some(String),
            "color" | "colorEnd" => Some(Color),
            "path" => Some(Path),
            "brightness" | "cornerRadius" | "opacity" | "rotation" | "saturation"
            | "scaleFactor" | "speed" | "zIndex" => Some(Float),
            "metadataElement" | "visible" => Some(Bool),
            "iterationCount" => Some(Uint),
            _ => None,
        },
        "badges" => |key| match key {
            "controllerPos" | "folderLinkPos" | "itemMargin" | "origin" | "pos"
            | "rotationOrigin" | "size" => Some(Pair),
            "badgeIconGradientType"
            | "controllerIconGradientType"
            | "direction"
            | "folderLinkIconGradientType"
            | "horizontalAlignment"
            | "interpolation"
            | "slots"
            | "stationary" => Some(String),
            "badgeIconColor"
            | "badgeIconColorEnd"
            | "controllerIconColor"
            | "controllerIconColorEnd"
            | "folderLinkIconColor"
            | "folderLinkIconColorEnd" => Some(Color),
            "customBadgeIcon" | "customControllerIcon" | "customFolderLinkIcon" => Some(Path),
            "controllerSize" | "folderLinkSize" | "opacity" | "rotation" | "zIndex" => Some(Float),
            "visible" => Some(Bool),
            "itemsPerLine" | "lines" => Some(Uint),
            _ => None,
        },
        "text" => |key| match key {
            "backgroundMargins" | "origin" | "pos" | "rotationOrigin" | "size" => Some(Pair),
            "containerType"
            | "defaultValue"
            | "gameselector"
            | "horizontalAlignment"
            | "letterCase"
            | "letterCaseSystemNameSuffix"
            | "metadata"
            | "stationary"
            | "systemdata"
            | "text"
            | "verticalAlignment" => Some(String),
            "backgroundColor" | "color" => Some(Color),
            "fontPath" => Some(Path),
            "backgroundCornerRadius"
            | "containerResetDelay"
            | "containerScrollGap"
            | "containerScrollSpeed"
            | "containerStartDelay"
            | "fontSize"
            | "lineSpacing"
            | "opacity"
            | "rotation"
            | "zIndex" => Some(Float),
            "container"
            | "containerVerticalSnap"
            | "metadataElement"
            | "systemNameSuffix"
            | "visible" => Some(Bool),
            "gameselectorEntry" => Some(Uint),
            _ => None,
        },
        "datetime" => |key| match key {
            "backgroundMargins" | "origin" | "pos" | "rotationOrigin" | "size" => Some(Pair),
            "defaultValue"
            | "format"
            | "gameselector"
            | "horizontalAlignment"
            | "letterCase"
            | "metadata"
            | "stationary"
            | "verticalAlignment" => Some(String),
            "backgroundColor" | "color" => Some(Color),
            "fontPath" => Some(Path),
            "backgroundCornerRadius"
            | "fontSize"
            | "lineSpacing"
            | "opacity"
            | "rotation"
            | "zIndex" => Some(Float),
            "displayRelative" | "visible" => Some(Bool),
            "gameselectorEntry" => Some(Uint),
            _ => None,
        },
        "gamelistinfo" => |key| match key {
            "origin" | "pos" | "rotationOrigin" | "size" => Some(Pair),
            "horizontalAlignment" | "stationary" | "verticalAlignment" => Some(String),
            "backgroundColor" | "color" => Some(Color),
            "fontPath" => Some(Path),
            "fontSize" | "opacity" | "rotation" | "zIndex" => Some(Float),
            "visible" => Some(Bool),
            _ => None,
        },
        "rating" => |key| match key {
            "origin" | "pos" | "rotationOrigin" | "size" => Some(Pair),
            "gameselector" | "interpolation" | "stationary" => Some(String),
            "color" => Some(Color),
            "filledPath" | "unfilledPath" => Some(Path),
            "opacity" | "rotation" | "zIndex" => Some(Float),
            "hideIfZero" | "overlay" | "visible" => Some(Bool),
            "gameselectorEntry" => Some(Uint),
            _ => None,
        },
        "gameselector" => |key| match key {
            "selection" => Some(String),
            "allowDuplicates" => Some(Bool),
            "gameCount" => Some(Uint),
            _ => None,
        },
        "helpsystem" => |key| match key {
            "backgroundHorizontalPadding"
            | "backgroundVerticalPadding"
            | "origin"
            | "originDimmed"
            | "pos"
            | "posDimmed"
            | "rotationOrigin" => Some(Pair),
            "backgroundGradientType" | "entries" | "entryLayout" | "letterCase" | "scope" => {
                Some(String)
            }
            "backgroundColor" | "backgroundColorEnd" | "iconColor" | "iconColorDimmed"
            | "textColor" | "textColorDimmed" => Some(Color),
            "customButtonIcon" | "fontPath" => Some(Path),
            "backgroundCornerRadius"
            | "entryRelativeScale"
            | "entrySpacing"
            | "entrySpacingDimmed"
            | "fontSize"
            | "fontSizeDimmed"
            | "iconTextSpacing"
            | "iconTextSpacingDimmed"
            | "opacity"
            | "opacityDimmed"
            | "rotation" => Some(Float),
            _ => None,
        },
        "systemstatus" => |key| match key {
            "backgroundHorizontalPadding"
            | "backgroundVerticalPadding"
            | "origin"
            | "pos"
            | "rotationOrigin" => Some(Pair),
            "backgroundGradientType" | "entries" | "scope" => Some(String),
            "backgroundColor" | "backgroundColorEnd" | "color" => Some(Color),
            "customIcon" | "fontPath" => Some(Path),
            "backgroundCornerRadius"
            | "entrySpacing"
            | "height"
            | "opacity"
            | "rotation"
            | "textRelativeScale" => Some(Float),
            _ => None,
        },
        "clock" => |key| match key {
            "backgroundHorizontalPadding"
            | "backgroundVerticalPadding"
            | "origin"
            | "pos"
            | "rotationOrigin"
            | "size" => Some(Pair),
            "backgroundGradientType"
            | "format"
            | "horizontalAlignment"
            | "scope"
            | "verticalAlignment" => Some(String),
            "backgroundColor" | "backgroundColorEnd" | "color" => Some(Color),
            "fontPath" => Some(Path),
            "backgroundCornerRadius" | "fontSize" | "opacity" | "rotation" => Some(Float),
            _ => None,
        },
        "sound" => |key| match key {
            "path" => Some(Path),
            _ => None,
        },
        _ => return None,
    })
}
