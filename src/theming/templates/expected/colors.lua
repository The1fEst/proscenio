border_colors = {
    inactive        = "1a1b20",
    outline         = "8e9099",
    outline_variant = "44474f",
    primary         = "adc6ff",
    secondary       = "bfc6dc",
    tertiary        = "debcdf",
}

hl.config({
    general = {
        col = {
            active_border   = "rgba(" .. border_colors.primary .. "FF)",
            inactive_border = "rgba(" .. border_colors.inactive .. "E6)",
        },
    },
    decoration = {
        glow = { color = "rgba(" .. border_colors.primary .. "EE)" },
    },
    misc = {
        background_color = "rgba(111318FF)",
    },
})

hl.window_rule({
    match        = { pin = 1 },
    border_color = "rgba(adc6ffAA) rgba(adc6ff77)",
})
