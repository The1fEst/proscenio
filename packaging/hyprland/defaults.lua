dofile("/usr/share/proscenio/hyprland/bindlibrary.lua")

hl.monitor({ output = "", mode = "preferred", position = "auto", scale = "auto" })

hl.config({
    general = {
        gaps_in = 4,
        gaps_out = 8,
        border_size = 2,
        resize_on_border = true,
        layout = "dwindle",
    },
    decoration = { rounding = 10 },
    dwindle = { preserve_split = true },
    input = {
        kb_layout = "us",
        follow_mouse = 1,
        touchpad = { natural_scroll = true },
    },
    ecosystem = {
        no_donation_nag = true,
        no_update_news = true,
    },
    misc = {
        disable_hyprland_logo = true,
        disable_splash_rendering = true,
        force_default_wallpaper = 0,
    },
})

hl.gesture({ fingers = 3, direction = "horizontal", action = "workspace" })

hl.window_rule({
    name = "suppress-maximize-events",
    match = { class = ".*" },
    suppress_event = "maximize",
})

local terminal = hl.dsp.exec_cmd("proscenio ipc call terminal open")
hl.bind("SUPER + Return", terminal, { description = "App: Terminal" })
hl.bind("SUPER + T", terminal, { description = "App: Terminal" })
hl.bind("CTRL + SHIFT + Escape", hl.dsp.exec_cmd("missioncenter"), { description = "App: Task manager" })

hl.bind("SUPER + Q", hl.dsp.window.close(), { description = "Window: Close" })
hl.bind("SUPER + W", hl.dsp.window.float({ action = "toggle" }), { description = "Window: Toggle floating" })
hl.bind("SUPER + D", hl.dsp.window.fullscreen({ mode = "fullscreen", action = "toggle" }), { description = "Window: Fullscreen" })
hl.bind("SUPER + F", function()
    if hl.plugin and hl.plugin.proscenio_hyprland then
        hl.plugin.proscenio_hyprland.toggle_fullscreen()
    else
        hl.dispatch(hl.dsp.window.fullscreen({ mode = "maximized", action = "toggle" }))
    end
end, { description = "Window: Maximize" })
hl.bind("SUPER + J", hl.dsp.layout("togglesplit"), { description = "Window: Toggle split" })
hl.bind("SUPER + P", hl.dsp.window.pin(), { description = "Window: Pin" })

for _, direction in ipairs({ "left", "right", "up", "down" }) do
    local key = direction:sub(1, 1):upper() .. direction:sub(2)
    hl.bind("SUPER + " .. key, hl.dsp.focus({ direction = direction }), { description = "Window: Focus " .. direction })
    hl.bind("SUPER + SHIFT + " .. key, hl.dsp.window.move({ direction = direction }), { description = "Window: Move " .. direction })
end

hl.bind("SUPER + mouse:272", hl.dsp.window.drag(), { mouse = true, description = "Window: Drag" })
hl.bind("SUPER + mouse:273", hl.dsp.window.resize(), { mouse = true, description = "Window: Resize" })
