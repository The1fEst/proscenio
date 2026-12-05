#include "../ButtonAppearance.hpp"
#include "Expect.hpp"

#include <format>
#include <vector>

constexpr SButtonPalette PALETTE = {.barColor = 0xFF202020, .titleColor = 0xFFE0E0E0, .closeColor = 0xFFF0A0A0};

static void testColorMixing() {
    struct SCase {
        const char* name;
        uint32_t    startColor;
        uint32_t    endColor;
        float       progress;
        uint32_t    expected;
    };

    const std::vector<SCase> CASES = {
        {"start", 0xFF102030, 0x80F0E0D0, 0, 0xFF102030},
        {"end", 0xFF102030, 0x80F0E0D0, 1, 0x80F0E0D0},
        {"every channel halfway, alpha too", 0x00000000, 0xFFFFFFFF, 0.5F, 0x80808080},
        {"each channel on its own", 0xFF00FF00, 0xFFFF0000, 0.25F, 0xFF40BF00},
    };

    for (const auto& testCase : CASES)
        expect(mixColors(testCase.startColor, testCase.endColor, testCase.progress) == testCase.expected, std::format("mix: {}", testCase.name));
}

static void testAppearance() {
    struct SCase {
        const char*       name;
        eBarButton        button;
        SButtonState      state;
        bool              isWindowFocused;
        SButtonAppearance expected;
    };

    constexpr SButtonState   IDLE           = {};
    constexpr SButtonState   CLOSE_HOVER    = {.hoveredButton = BAR_BUTTON_CLOSE};
    constexpr SButtonState   CLOSE_PRESS    = {.hoveredButton = BAR_BUTTON_CLOSE, .pressedButton = BAR_BUTTON_CLOSE};
    constexpr SButtonState   MAXIMIZE_HOVER = {.hoveredButton = BAR_BUTTON_MAXIMIZE};
    constexpr SButtonState   MAXIMIZE_PRESS = {.hoveredButton = BAR_BUTTON_MAXIMIZE, .pressedButton = BAR_BUTTON_MAXIMIZE};

    const std::vector<SCase> CASES = {
        {"idle: clear circle in the title color, plain icon", BAR_BUTTON_MINIMIZE, IDLE, true, {.circleColor = 0x00E0E0E0}},
        {"idle unfocused: the same", BAR_BUTTON_MINIMIZE, IDLE, false, {.circleColor = 0x00E0E0E0}},
        {"idle close: clear circle in its hover color", BAR_BUTTON_CLOSE, IDLE, true, {.circleColor = 0x00ECB0B0}},
        {"idle close unfocused: clear circle in the close color", BAR_BUTTON_CLOSE, IDLE, false, {.circleColor = 0x00F0A0A0}},
        {"hovered: title color circle, inverted icon", BAR_BUTTON_MAXIMIZE, MAXIMIZE_HOVER, true, {.circleColor = 0xFFE0E0E0, .invertedIconAlpha = 1}},
        {"hovered unfocused: the same", BAR_BUTTON_MAXIMIZE, MAXIMIZE_HOVER, false, {.circleColor = 0xFFE0E0E0, .invertedIconAlpha = 1}},
        {"pressed: circle 30 % from the bar to the title color", BAR_BUTTON_MAXIMIZE, MAXIMIZE_PRESS, true, {.circleColor = 0xFF5A5A5A, .invertedIconAlpha = 1}},
        {"hovered close: close color 25 % toward the title color", BAR_BUTTON_CLOSE, CLOSE_HOVER, true, {.circleColor = 0xFFECB0B0, .invertedIconAlpha = 1}},
        {"hovered close unfocused: the close color", BAR_BUTTON_CLOSE, CLOSE_HOVER, false, {.circleColor = 0xFFF0A0A0, .invertedIconAlpha = 1}},
        {"pressed close: close color halfway to the bar color", BAR_BUTTON_CLOSE, CLOSE_PRESS, true, {.circleColor = 0xFF886060, .invertedIconAlpha = 1}},
        {"pressed close unfocused: the same", BAR_BUTTON_CLOSE, CLOSE_PRESS, false, {.circleColor = 0xFF886060, .invertedIconAlpha = 1}},
        {"neighbor of a hovered button: idle", BAR_BUTTON_MINIMIZE, CLOSE_HOVER, true, {.circleColor = 0x00E0E0E0}},
        {"neighbor of a pressed button: idle", BAR_BUTTON_CLOSE, MAXIMIZE_PRESS, true, {.circleColor = 0x00ECB0B0}},
    };

    for (const auto& testCase : CASES)
        expect(computeButtonAppearance(testCase.button, testCase.state, PALETTE, testCase.isWindowFocused) == testCase.expected, std::format("appearance: {}", testCase.name));
}

static void testArmedButton() {
    const auto          LAYOUT = computeBarLayout(300, 40, BUTTON_SIDE_RIGHT, 22);
    CButtonStateMachine machine;

    const auto          computeCloseAppearance = [&machine] { return computeButtonAppearance(BAR_BUTTON_CLOSE, machine.state(), PALETTE, true); };

    constexpr SButtonAppearance PRESSED_APPEARANCE = {.circleColor = 0xFF886060, .invertedIconAlpha = 1};
    constexpr SButtonAppearance IDLE_APPEARANCE    = {.circleColor = 0x00ECB0B0};

    machine.onPointerMove(LAYOUT, 280, 20);
    machine.onPress();
    expect(computeCloseAppearance() == PRESSED_APPEARANCE, "armed on the button: pressed");

    machine.onPointerMove(LAYOUT, 250, 20);
    expect(computeCloseAppearance() == IDLE_APPEARANCE, "armed on a neighbor: idle");
    expect(computeButtonAppearance(BAR_BUTTON_MAXIMIZE, machine.state(), PALETTE, true) == SButtonAppearance{.circleColor = 0x00E0E0E0}, "neighbor of an armed button: idle");

    machine.onPointerMove(LAYOUT, 100, 20);
    expect(computeCloseAppearance() == IDLE_APPEARANCE, "armed on the free area: idle");

    machine.onPointerLeave();
    expect(computeCloseAppearance() == IDLE_APPEARANCE, "armed off the bar: idle");

    machine.onPointerMove(LAYOUT, 280, 20);
    expect(computeCloseAppearance() == PRESSED_APPEARANCE, "back on the button: pressed");
}

static void testIconSelection() {
    struct SCase {
        const char* name;
        eBarButton  button;
        bool        isWindowMaximized;
        eBarIcon    expected;
    };

    const std::vector<SCase> CASES = {
        {"close", BAR_BUTTON_CLOSE, false, BAR_ICON_CLOSE},
        {"close on a maximized window", BAR_BUTTON_CLOSE, true, BAR_ICON_CLOSE},
        {"minimize", BAR_BUTTON_MINIMIZE, false, BAR_ICON_MINIMIZE},
        {"minimize on a maximized window", BAR_BUTTON_MINIMIZE, true, BAR_ICON_MINIMIZE},
        {"maximize", BAR_BUTTON_MAXIMIZE, false, BAR_ICON_MAXIMIZE},
        {"maximize on a maximized window", BAR_BUTTON_MAXIMIZE, true, BAR_ICON_RESTORE},
    };

    for (const auto& testCase : CASES)
        expect(selectIcon(testCase.button, testCase.isWindowMaximized) == testCase.expected, std::format("icon: {}", testCase.name));
}

int main() {
    testColorMixing();
    testAppearance();
    testArmedButton();
    testIconSelection();

    return reportResult("ButtonAppearanceTests");
}
