hl.layer_rule({ match = { namespace = "proscenio:.*" }, blur_popups = true })
hl.layer_rule({ match = { namespace = "proscenio:.*" }, blur = true })
hl.layer_rule({ match = { namespace = "proscenio:.*" }, ignore_alpha = 0.79 })
hl.layer_rule({ match = { namespace = "proscenio:bar" }, animation = "slide" })
hl.layer_rule({ match = { namespace = "proscenio:actionCenter" }, no_anim = true })
hl.layer_rule({ match = { namespace = "proscenio:cheatsheet" }, animation = "slide bottom" })
hl.layer_rule({ match = { namespace = "proscenio:dock" }, animation = "slide bottom" })
hl.layer_rule({ match = { namespace = "proscenio:screenCorners" }, animation = "popin 120%" })
hl.layer_rule({ match = { namespace = "proscenio:notificationPopup" }, animation = "fade" })
hl.layer_rule({ match = { namespace = "proscenio:overlay" }, no_anim = true })
hl.layer_rule({ match = { namespace = "proscenio:overlay" }, ignore_alpha = 1 })
hl.layer_rule({ match = { namespace = "proscenio:overview" }, no_anim = true })
hl.layer_rule({ match = { namespace = "proscenio:osk" }, animation = "slide bottom" })
hl.layer_rule({ match = { namespace = "proscenio:polkit" }, no_anim = true })
hl.layer_rule({ match = { namespace = "proscenio:popup" }, xray = false })
hl.layer_rule({ match = { namespace = "proscenio:popup" }, ignore_alpha = 1 })
hl.layer_rule({ match = { namespace = "proscenio:mediaControls" }, ignore_alpha = 1 })
hl.layer_rule({ match = { namespace = "proscenio:volumeMixer" }, ignore_alpha = 1 })
hl.layer_rule({ match = { namespace = "proscenio:reloadPopup" }, animation = "slide" })
hl.layer_rule({ match = { namespace = "proscenio:regionSelector" }, no_anim = true })
hl.layer_rule({ match = { namespace = "proscenio:screenshot" }, no_anim = true })
hl.layer_rule({ match = { namespace = "proscenio:session" }, blur = true })
hl.layer_rule({ match = { namespace = "proscenio:session" }, no_anim = true })
hl.layer_rule({ match = { namespace = "proscenio:session" }, ignore_alpha = 0 })
hl.layer_rule({ match = { namespace = "proscenio:sidebarRight" }, animation = "slide right" })
hl.layer_rule({ match = { namespace = "proscenio:sidebarLeft" }, animation = "slide left" })
hl.layer_rule({ match = { namespace = "proscenio:verticalBar" }, animation = "slide" })
hl.layer_rule({ match = { namespace = "proscenio:osk" }, order = -1 })
hl.layer_rule({ match = { namespace = "proscenio:wallpaperSelector" }, animation = "slide top" })

hl.window_rule({
    name = "float-proscenio-settings",
    match = { title = "^proscenio Settings$" },
    float = true,
    center = true,
})

hl.window_rule({
    name = "float-proscenio-welcome",
    match = { title = "^proscenio Welcome$" },
    float = true,
    center = true,
})

hl.bind("SUPER + F", function()
    if hl.plugin and hl.plugin.proscenio_hyprland then
        hl.plugin.proscenio_hyprland.toggle_fullscreen()
    else
        hl.dispatch(hl.dsp.window.fullscreen({ mode = "maximized", action = "toggle" }))
    end
end, { description = "Window: Maximize" })

local function cycle_windows(is_backward)
    local workspace = hl.get_active_workspace()
    if workspace and workspace.tiled_layout == "monocle" then
        hl.dispatch(hl.dsp.layout(is_backward and "cycleprev" or "cyclenext"))
    else
        hl.dispatch(hl.dsp.window.cycle_next({ prev = is_backward }))
    end
end

hl.bind("SUPER + SHIFT + Left", function()
    cycle_windows(true)
end, { repeating = true, description = "Window: Cycle to previous window" })
hl.bind("SUPER + SHIFT + Right", function()
    cycle_windows(false)
end, { repeating = true, description = "Window: Cycle to next window" })
