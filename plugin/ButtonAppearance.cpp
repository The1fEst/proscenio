#include "ButtonAppearance.hpp"

#include <cmath>

constexpr float    PRESS_TITLE_MIX               = 0.3F;
constexpr float    FOCUSED_CLOSE_HOVER_TITLE_MIX = 0.25F;
constexpr float    CLOSE_PRESS_BAR_MIX           = 0.5F;
constexpr uint32_t RGB_MASK                      = 0x00FFFFFF;

uint32_t           mixColors(uint32_t startColor, uint32_t endColor, float progress) {
    uint32_t mixedColor = 0;

    for (int shift = 0; shift < 32; shift += 8) {
        const float START_CHANNEL = (startColor >> shift) & 0xFF;
        const float END_CHANNEL   = (endColor >> shift) & 0xFF;
        mixedColor |= static_cast<uint32_t>(std::lround(START_CHANNEL + (END_CHANNEL - START_CHANNEL) * progress)) << shift;
    }

    return mixedColor;
}

SButtonAppearance computeButtonAppearance(eBarButton button, const SButtonState& state, const SButtonPalette& palette, bool isWindowFocused) {
    const bool IS_CLOSE = button == BAR_BUTTON_CLOSE;

    if (state.pressedButton == button)
        return {
            .circleColor       = IS_CLOSE ? mixColors(palette.closeColor, palette.barColor, CLOSE_PRESS_BAR_MIX) : mixColors(palette.barColor, palette.titleColor, PRESS_TITLE_MIX),
            .invertedIconAlpha = 1,
        };

    uint32_t hoverColor = palette.titleColor;

    if (IS_CLOSE)
        hoverColor = isWindowFocused ? mixColors(palette.closeColor, palette.titleColor, FOCUSED_CLOSE_HOVER_TITLE_MIX) : palette.closeColor;

    if (state.hoveredButton == button)
        return {.circleColor = hoverColor, .invertedIconAlpha = 1};

    return {.circleColor = hoverColor & RGB_MASK, .invertedIconAlpha = 0};
}

eBarIcon selectIcon(eBarButton button, bool isWindowMaximized) {
    switch (button) {
        case BAR_BUTTON_CLOSE: return BAR_ICON_CLOSE;
        case BAR_BUTTON_MINIMIZE: return BAR_ICON_MINIMIZE;
        case BAR_BUTTON_MAXIMIZE: return isWindowMaximized ? BAR_ICON_RESTORE : BAR_ICON_MAXIMIZE;
    }

    return BAR_ICON_CLOSE;
}
