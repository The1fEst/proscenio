hl.monitor({ output = "", mode = "preferred", position = "auto", scale = "auto" })

hl.config({
    animations = { enabled = false },
    ecosystem = {
        no_donation_nag = true,
        no_update_news = true,
    },
    misc = {
        background_color = "rgb(000000)",
        disable_hyprland_logo = true,
        disable_scale_notification = true,
        disable_splash_rendering = true,
        disable_watchdog_warning = true,
        force_default_wallpaper = 0,
    },
    xwayland = { enabled = false },
})

-- `proscenio greeter` writes the monitors and the keyboard of the selected user here.
local apply_user_settings = loadfile("/var/lib/proscenio/greeter-state/hyprland.lua")
if apply_user_settings then
    pcall(apply_user_settings)
end

hl.on("hyprland.start", function()
    hl.exec_cmd(
        "systemd-cat --identifier=proscenio-greeter --stderr-priority=warning sh -c 'exec proscenio greeter'; "
            .. "hyprctl dispatch 'hl.dsp.exit()'"
    )
end)
