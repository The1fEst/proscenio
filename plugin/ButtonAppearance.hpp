#pragma once

#include "ButtonStateMachine.hpp"

#include <cstdint>

struct SButtonPalette {
    uint32_t barColor   = 0;
    uint32_t titleColor = 0;
    uint32_t closeColor = 0;
};

struct SButtonAppearance {
    uint32_t circleColor       = 0;
    float    invertedIconAlpha = 0;

    bool     operator==(const SButtonAppearance&) const = default;
};

uint32_t          mixColors(uint32_t startColor, uint32_t endColor, float progress);
SButtonAppearance computeButtonAppearance(eBarButton button, const SButtonState& state, const SButtonPalette& palette, bool isWindowFocused);
eBarIcon          selectIcon(eBarButton button, bool isWindowMaximized);
