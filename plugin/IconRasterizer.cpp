#include "IconRasterizer.hpp"

#include <algorithm>
#include <cmath>

constexpr double ICON_DESIGN_SIZE = 18;

CairoSurfacePtr rasterizeIcon(eBarIcon icon, const SIconColor& color, int surfaceSize, double strokeWidth) {
    CairoSurfacePtr surface{cairo_image_surface_create(CAIRO_FORMAT_ARGB32, surfaceSize, surfaceSize)};
    auto*           cairo = cairo_create(surface.get());

    cairo_scale(cairo, surfaceSize / ICON_DESIGN_SIZE, surfaceSize / ICON_DESIGN_SIZE);

    cairo_set_source_rgba(cairo, color.red, color.green, color.blue, color.alpha);
    cairo_set_line_width(cairo, std::max(strokeWidth, ICON_DESIGN_SIZE / surfaceSize));
    cairo_set_line_cap(cairo, CAIRO_LINE_CAP_ROUND);
    cairo_set_line_join(cairo, CAIRO_LINE_JOIN_MITER);

    switch (icon) {
        case BAR_ICON_MINIMIZE:
            cairo_move_to(cairo, 4, 7);
            cairo_line_to(cairo, 9, 12);
            cairo_line_to(cairo, 14, 7);
            break;
        case BAR_ICON_MAXIMIZE:
            cairo_move_to(cairo, 4, 11);
            cairo_line_to(cairo, 9, 6);
            cairo_line_to(cairo, 14, 11);
            break;
        case BAR_ICON_RESTORE:
            cairo_set_line_join(cairo, CAIRO_LINE_JOIN_ROUND);
            cairo_move_to(cairo, 4, 9);
            cairo_line_to(cairo, 9, 4);
            cairo_line_to(cairo, 14, 9);
            cairo_line_to(cairo, 9, 14);
            cairo_close_path(cairo);
            break;
        case BAR_ICON_CLOSE:
            cairo_move_to(cairo, 5, 5);
            cairo_line_to(cairo, 13, 13);
            cairo_move_to(cairo, 13, 5);
            cairo_line_to(cairo, 5, 13);
            break;
    }

    cairo_stroke(cairo);
    cairo_destroy(cairo);

    cairo_surface_flush(surface.get());

    return surface;
}

CairoSurfacePtr rasterizeDisc(const SIconColor& color, int surfaceSize) {
    CairoSurfacePtr surface{cairo_image_surface_create(CAIRO_FORMAT_ARGB32, surfaceSize, surfaceSize)};
    auto*           cairo = cairo_create(surface.get());

    cairo_scale(cairo, surfaceSize / ICON_DESIGN_SIZE, surfaceSize / ICON_DESIGN_SIZE);
    cairo_set_source_rgba(cairo, color.red, color.green, color.blue, color.alpha);
    cairo_arc(cairo, ICON_DESIGN_SIZE / 2, ICON_DESIGN_SIZE / 2, ICON_DESIGN_SIZE / 2, 0, 2 * M_PI);
    cairo_fill(cairo);
    cairo_destroy(cairo);

    cairo_surface_flush(surface.get());

    return surface;
}
