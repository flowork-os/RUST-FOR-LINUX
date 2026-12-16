#define _GNU_SOURCE

#include <cairo.h>
#include <linux/input-event-codes.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>
#include <wayland-client.h>
#include "xdg-shell-client-protocol.h"

#define WINDOW_WIDTH 1120
#define WINDOW_HEIGHT 620
#define POPUP_WIDTH 250
#define POPUP_HEIGHT 142
#define SUBMENU_WIDTH 220
#define SUBMENU_HEIGHT 112
#define MAIN_BUTTON_X 42
#define MAIN_BUTTON_Y 110
#define EDGE_BUTTON_X(width) ((width) - 292)
#define EDGE_BUTTON_Y(height) ((height) - 78)
#define REPOSITION_ANCHOR_X 600
#define REPOSITION_ANCHOR_Y 250

struct app;

struct shm_buffer {
    struct app *app;
    struct wl_buffer *buffer;
    void *data;
    size_t size;
    bool released;
    bool retired;
    struct shm_buffer *next;
};

struct popup_surface {
    struct app *app;
    struct wl_surface *surface;
    struct xdg_surface *xdg_surface;
    struct xdg_popup *popup;
    struct shm_buffer *buffer;
    int width;
    int height;
    int level;
    bool active;
};

struct app {
    struct wl_display *display;
    struct wl_registry *registry;
    struct wl_compositor *compositor;
    struct wl_shm *shm;
    struct wl_seat *seat;
    struct wl_pointer *pointer;
    struct wl_keyboard *keyboard;
    struct xdg_wm_base *wm_base;

    struct wl_surface *main_surface;
    struct xdg_surface *main_xdg_surface;
    struct xdg_toplevel *toplevel;
    struct shm_buffer *main_buffer;
    int main_width;
    int main_height;
    struct popup_surface popups[2];
    struct shm_buffer *buffers;

    struct wl_surface *pointer_surface;
    struct wl_surface *keyboard_surface;
    double pointer_x;
    double pointer_y;
    int popup_anchor_x;
    int popup_anchor_y;
    bool popup_uses_alternate_anchor;
    bool has_last_reposition_key_time;
    uint32_t last_reposition_key_time;
    uint32_t reposition_token;
    bool running;
};

static void unlink_buffer(struct shm_buffer *buffer)
{
    struct shm_buffer **cursor = &buffer->app->buffers;
    while (*cursor && *cursor != buffer) {
        cursor = &(*cursor)->next;
    }
    if (*cursor) {
        *cursor = buffer->next;
    }
}

static void free_buffer(struct shm_buffer *buffer)
{
    unlink_buffer(buffer);
    if (buffer->buffer) {
        wl_buffer_destroy(buffer->buffer);
    }
    munmap(buffer->data, buffer->size);
    free(buffer);
}

static void buffer_release(void *data, struct wl_buffer *wl_buffer)
{
    (void)wl_buffer;
    struct shm_buffer *buffer = data;
    buffer->released = true;
    if (buffer->retired) {
        free_buffer(buffer);
    }
}

static const struct wl_buffer_listener buffer_listener = {
    .release = buffer_release,
};

static void retire_buffer(struct shm_buffer *buffer)
{
    if (!buffer) {
        return;
    }
    buffer->retired = true;
    if (buffer->released) {
        free_buffer(buffer);
    }
}

static void rounded_rectangle(cairo_t *cr, double x, double y, double width,
                              double height, double radius)
{
    cairo_new_sub_path(cr);
    cairo_arc(cr, x + width - radius, y + radius, radius, -1.5708, 0);
    cairo_arc(cr, x + width - radius, y + height - radius, radius, 0, 1.5708);
    cairo_arc(cr, x + radius, y + height - radius, radius, 1.5708, 3.1416);
    cairo_arc(cr, x + radius, y + radius, radius, 3.1416, 4.7124);
    cairo_close_path(cr);
}

static void draw_text(cairo_t *cr, const char *text, double x, double y,
                      double size, bool bold)
{
    cairo_select_font_face(cr, "Sans",
                          bold ? CAIRO_FONT_SLANT_NORMAL : CAIRO_FONT_SLANT_NORMAL,
                          bold ? CAIRO_FONT_WEIGHT_BOLD : CAIRO_FONT_WEIGHT_NORMAL);
    cairo_set_font_size(cr, size);
    cairo_move_to(cr, x, y);
    cairo_show_text(cr, text);
}

static struct shm_buffer *create_shm_buffer(struct app *app, int width, int height,
                                            int kind, int level)
{
    int stride = cairo_format_stride_for_width(CAIRO_FORMAT_ARGB32, width);
    size_t size = (size_t)stride * (size_t)height;
    int fd = memfd_create("flowork-xdg-popup-demo", MFD_CLOEXEC);
    if (fd < 0 || ftruncate(fd, (off_t)size) < 0) {
        perror("create shared-memory file");
        if (fd >= 0) {
            close(fd);
        }
        return NULL;
    }

    void *pixels = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (pixels == MAP_FAILED) {
        perror("map shared-memory buffer");
        close(fd);
        return NULL;
    }

    struct wl_shm_pool *pool = wl_shm_create_pool(app->shm, fd, (int)size);
    struct wl_buffer *wl_buffer = wl_shm_pool_create_buffer(
        pool, 0, width, height, stride, WL_SHM_FORMAT_ARGB8888);
    wl_shm_pool_destroy(pool);
    close(fd);

    struct shm_buffer *buffer = calloc(1, sizeof(*buffer));
    if (!buffer) {
        perror("allocate buffer state");
        wl_buffer_destroy(wl_buffer);
        munmap(pixels, size);
        return NULL;
    }

    buffer->app = app;
    buffer->buffer = wl_buffer;
    buffer->data = pixels;
    buffer->size = size;
    buffer->next = app->buffers;
    app->buffers = buffer;
    wl_buffer_add_listener(wl_buffer, &buffer_listener, buffer);

    cairo_surface_t *image = cairo_image_surface_create_for_data(
        pixels, CAIRO_FORMAT_ARGB32, width, height, stride);
    cairo_t *cr = cairo_create(image);

    if (kind == 0) {
        cairo_set_source_rgb(cr, 0.045, 0.065, 0.105);
        cairo_paint(cr);
        cairo_set_source_rgb(cr, 0.9, 0.97, 1.0);
        draw_text(cr, "Smithay xdg_popup demo", 42, 56, 27, true);
        draw_text(cr, "Click the button to request a real xdg_popup.", 44, 83, 15, false);

        rounded_rectangle(cr, MAIN_BUTTON_X, MAIN_BUTTON_Y, 250, 58, 12);
        cairo_set_source_rgb(cr, 0.08, 0.23, 0.31);
        cairo_fill_preserve(cr);
        cairo_set_source_rgb(cr, 0.28, 0.82, 0.88);
        cairo_set_line_width(cr, 2);
        cairo_stroke(cr);
        cairo_set_source_rgb(cr, 0.9, 0.98, 1.0);
        draw_text(cr, "Open popup", 68, 147, 20, true);
        draw_text(cr, "Click outside the menu to test dismissal.", 44, 207, 14, false);

        const int edge_button_x = EDGE_BUTTON_X(width);
        const int edge_button_y = EDGE_BUTTON_Y(height);
        rounded_rectangle(cr, edge_button_x, edge_button_y, 250, 58, 12);
        cairo_set_source_rgb(cr, 0.08, 0.23, 0.31);
        cairo_fill_preserve(cr);
        cairo_set_source_rgb(cr, 0.95, 0.61, 0.27);
        cairo_set_line_width(cr, 2);
        cairo_stroke(cr);
        cairo_set_source_rgb(cr, 0.9, 0.98, 1.0);
        draw_text(cr, "Open edge popup", edge_button_x + 25,
                  edge_button_y + 37, 19, true);
        draw_text(cr, "Anchor near the output's bottom-right edge.",
                  edge_button_x - 20, edge_button_y - 15, 13, false);
        draw_text(cr, "Drag the bottom-right corner to resize.",
                  44, height - 27, 13, false);
        cairo_set_source_rgb(cr, 0.95, 0.61, 0.27);
        cairo_set_line_width(cr, 3);
        for (int offset = 0; offset < 3; ++offset) {
            cairo_move_to(cr, width - 7 - offset * 7, height - 21);
            cairo_line_to(cr, width - 21, height - 7 - offset * 7);
        }
        cairo_stroke(cr);
    } else {
        cairo_set_source_rgb(cr, 0.045, 0.07, 0.12);
        cairo_paint(cr);
        rounded_rectangle(cr, 1, 1, width - 2, height - 2, 12);
        cairo_set_source_rgb(cr, 0.055, 0.085, 0.14);
        cairo_fill_preserve(cr);
        cairo_set_source_rgb(cr, 0.24, 0.75, 0.83);
        cairo_set_line_width(cr, 2);
        cairo_stroke(cr);

        if (level == 0) {
            draw_text(cr, "xdg_popup", 18, 30, 17, true);
            rounded_rectangle(cr, 12, 45, width - 24, 38, 7);
            cairo_set_source_rgb(cr, 0.1, 0.2, 0.29);
            cairo_fill(cr);
            cairo_set_source_rgb(cr, 0.9, 0.97, 1.0);
            draw_text(cr, "Open nested popup", 23, 70, 14, false);
            rounded_rectangle(cr, 12, 92, width - 24, 38, 7);
            cairo_set_source_rgb(cr, 0.1, 0.2, 0.29);
            cairo_fill(cr);
            cairo_set_source_rgb(cr, 0.9, 0.97, 1.0);
            draw_text(cr, "Reposition popup (R)", 23, 117, 13, false);
        } else {
            draw_text(cr, "Nested xdg_popup", 18, 30, 16, true);
            draw_text(cr, "Nested grab is active.", 18, 63, 13, false);
            draw_text(cr, "Click to close submenu.", 18, 88, 13, false);
        }
    }

    cairo_destroy(cr);
    cairo_surface_flush(image);
    cairo_surface_destroy(image);
    return buffer;
}

static void attach_buffer(struct wl_surface *surface, struct shm_buffer *buffer,
                          int width, int height)
{
    wl_surface_attach(surface, buffer->buffer, 0, 0);
    wl_surface_damage(surface, 0, 0, width, height);
    wl_surface_commit(surface);
}

static void close_popup_tree(struct app *app, int first_level);

static void destroy_popup(struct popup_surface *popup)
{
    if (!popup->active) {
        return;
    }
    popup->active = false;
    if (popup->popup) {
        xdg_popup_destroy(popup->popup);
        popup->popup = NULL;
    }
    if (popup->xdg_surface) {
        xdg_surface_destroy(popup->xdg_surface);
        popup->xdg_surface = NULL;
    }
    if (popup->surface) {
        wl_surface_destroy(popup->surface);
        popup->surface = NULL;
    }
    retire_buffer(popup->buffer);
    popup->buffer = NULL;
}

static void close_popup_tree(struct app *app, int first_level)
{
    for (int level = 1; level >= first_level; --level) {
        destroy_popup(&app->popups[level]);
    }
}

static void popup_done(void *data, struct xdg_popup *xdg_popup)
{
    (void)xdg_popup;
    struct popup_surface *popup = data;
    fprintf(stderr, "popup level %d dismissed by compositor\n", popup->level);
    close_popup_tree(popup->app, popup->level);
}

static void popup_configure(void *data, struct xdg_popup *xdg_popup, int32_t x,
                            int32_t y, int32_t width, int32_t height)
{
    (void)xdg_popup;
    struct popup_surface *popup = data;
    if (width > 0) {
        popup->width = width;
    }
    if (height > 0) {
        popup->height = height;
    }
    fprintf(stderr, "popup level %d configured at %d,%d size %dx%d\n",
            popup->level, x, y, popup->width, popup->height);
}

static void popup_repositioned(void *data, struct xdg_popup *xdg_popup,
                               uint32_t token)
{
    (void)xdg_popup;
    struct popup_surface *popup = data;
    fprintf(stderr, "popup level %d repositioned (token %u)\n",
            popup->level, token);
}

static const struct xdg_popup_listener popup_listener = {
    .configure = popup_configure,
    .popup_done = popup_done,
    .repositioned = popup_repositioned,
};

static void xdg_surface_configure(void *data, struct xdg_surface *xdg_surface,
                                  uint32_t serial)
{
    xdg_surface_ack_configure(xdg_surface, serial);

    if (data == NULL) {
        return;
    }

    struct popup_surface *popup = data;
    if (!popup->active) {
        return;
    }
    if (popup->buffer) {
        wl_surface_commit(popup->surface);
        fprintf(stderr, "popup level %d applied configure with surface commit\n",
                popup->level);
        return;
    }

    popup->buffer = create_shm_buffer(popup->app, popup->width, popup->height,
                                      1, popup->level);
    if (!popup->buffer) {
        popup->app->running = false;
        return;
    }
    attach_buffer(popup->surface, popup->buffer, popup->width, popup->height);
}

static const struct xdg_surface_listener xdg_surface_listener = {
    .configure = xdg_surface_configure,
};

static void main_xdg_surface_configure(void *data, struct xdg_surface *xdg_surface,
                                       uint32_t serial)
{
    xdg_surface_ack_configure(xdg_surface, serial);
    struct app *app = data;
    struct shm_buffer *old_buffer = app->main_buffer;
    app->main_buffer = create_shm_buffer(
        app, app->main_width, app->main_height, 0, 0);
    if (!app->main_buffer) {
        app->running = false;
        return;
    }
    attach_buffer(app->main_surface, app->main_buffer,
                  app->main_width, app->main_height);
    retire_buffer(old_buffer);
}

static const struct xdg_surface_listener main_xdg_surface_listener = {
    .configure = main_xdg_surface_configure,
};

static void open_popup(struct app *app, int level, struct xdg_surface *parent,
                       uint32_t serial)
{
    struct popup_surface *popup = &app->popups[level];
    if (popup->active || !app->pointer) {
        return;
    }

    popup->app = app;
    popup->width = level == 0 ? POPUP_WIDTH : SUBMENU_WIDTH;
    popup->height = level == 0 ? POPUP_HEIGHT : SUBMENU_HEIGHT;
    popup->level = level;
    popup->active = true;
    popup->surface = wl_compositor_create_surface(app->compositor);
    popup->xdg_surface = xdg_wm_base_get_xdg_surface(app->wm_base, popup->surface);
    xdg_surface_add_listener(popup->xdg_surface, &xdg_surface_listener, popup);

    struct xdg_positioner *positioner = xdg_wm_base_create_positioner(app->wm_base);
    xdg_positioner_set_size(positioner, popup->width, popup->height);
    xdg_positioner_set_constraint_adjustment(
        positioner, XDG_POSITIONER_CONSTRAINT_ADJUSTMENT_SLIDE_X |
                        XDG_POSITIONER_CONSTRAINT_ADJUSTMENT_SLIDE_Y);
    if (level == 0) {
        xdg_positioner_set_anchor_rect(positioner, app->popup_anchor_x,
                                       app->popup_anchor_y, 250, 58);
        xdg_positioner_set_anchor(positioner, XDG_POSITIONER_ANCHOR_BOTTOM_LEFT);
        xdg_positioner_set_gravity(positioner, XDG_POSITIONER_GRAVITY_BOTTOM_RIGHT);
    } else {
        xdg_positioner_set_anchor_rect(positioner, POPUP_WIDTH - 8, 52, 1, 1);
        xdg_positioner_set_anchor(positioner, XDG_POSITIONER_ANCHOR_TOP_RIGHT);
        xdg_positioner_set_gravity(positioner, XDG_POSITIONER_GRAVITY_TOP_RIGHT);
    }

    popup->popup = xdg_surface_get_popup(popup->xdg_surface, parent, positioner);
    xdg_popup_add_listener(popup->popup, &popup_listener, popup);
    xdg_positioner_destroy(positioner);
    xdg_popup_grab(popup->popup, app->seat, serial);
    wl_surface_commit(popup->surface);
}

static void reposition_popup(struct app *app)
{
    struct popup_surface *popup = &app->popups[0];
    if (!popup->active || !popup->popup) {
        fprintf(stderr, "Reposition ignored: no root popup is active\n");
        return;
    }
    if (xdg_popup_get_version(popup->popup) < XDG_POPUP_REPOSITION_SINCE_VERSION) {
        fprintf(stderr, "Reposition unavailable: compositor supports xdg-shell version %u\n",
                xdg_popup_get_version(popup->popup));
        return;
    }

    const bool use_alternate_anchor = !app->popup_uses_alternate_anchor;
    const int anchor_x =
        use_alternate_anchor ? REPOSITION_ANCHOR_X : MAIN_BUTTON_X;
    const int anchor_y =
        use_alternate_anchor ? REPOSITION_ANCHOR_Y : MAIN_BUTTON_Y;
    struct xdg_positioner *positioner =
        xdg_wm_base_create_positioner(app->wm_base);
    xdg_positioner_set_size(positioner, POPUP_WIDTH, POPUP_HEIGHT);
    xdg_positioner_set_anchor_rect(positioner, anchor_x, anchor_y, 250, 58);
    xdg_positioner_set_anchor(positioner, XDG_POSITIONER_ANCHOR_BOTTOM_LEFT);
    xdg_positioner_set_gravity(positioner, XDG_POSITIONER_GRAVITY_BOTTOM_RIGHT);
    xdg_positioner_set_constraint_adjustment(
        positioner, XDG_POSITIONER_CONSTRAINT_ADJUSTMENT_SLIDE_X |
                        XDG_POSITIONER_CONSTRAINT_ADJUSTMENT_SLIDE_Y);
    xdg_positioner_set_reactive(positioner);
    xdg_positioner_set_parent_size(positioner, WINDOW_WIDTH, WINDOW_HEIGHT);
    xdg_popup_reposition(popup->popup, positioner, ++app->reposition_token);
    xdg_positioner_destroy(positioner);
    app->popup_uses_alternate_anchor = use_alternate_anchor;
    fprintf(stderr, "Requested popup reposition to %s anchor\n",
            use_alternate_anchor ? "in-view" : "main");
}

static void keyboard_keymap(void *data, struct wl_keyboard *keyboard,
                            uint32_t format, int32_t fd, uint32_t size)
{
    (void)data;
    (void)keyboard;
    (void)format;
    (void)size;
    close(fd);
}

static const char *keyboard_focus_name(struct app *app)
{
    if (app->keyboard_surface == app->main_surface) {
        return "main surface";
    }
    if (app->keyboard_surface == app->popups[0].surface) {
        return "root popup";
    }
    if (app->keyboard_surface == app->popups[1].surface) {
        return "nested popup";
    }
    return "no demo surface";
}

static void keyboard_enter(void *data, struct wl_keyboard *keyboard,
                           uint32_t serial, struct wl_surface *surface,
                           struct wl_array *keys)
{
    (void)keyboard;
    (void)serial;
    (void)keys;
    struct app *app = data;
    app->keyboard_surface = surface;
    fprintf(stderr, "Keyboard focus entered %s\n", keyboard_focus_name(app));
}

static void keyboard_leave(void *data, struct wl_keyboard *keyboard,
                           uint32_t serial, struct wl_surface *surface)
{
    (void)keyboard;
    (void)serial;
    struct app *app = data;
    if (app->keyboard_surface == surface) {
        app->keyboard_surface = NULL;
    }
}

static void keyboard_key(void *data, struct wl_keyboard *keyboard,
                         uint32_t serial, uint32_t time, uint32_t key,
                         uint32_t state)
{
    (void)keyboard;
    (void)serial;
    (void)time;
    struct app *app = data;
    if (state != WL_KEYBOARD_KEY_STATE_PRESSED) {
        return;
    }

    fprintf(stderr, "Key %u received by %s\n", key,
            keyboard_focus_name(app));
    if (key == KEY_R && app->popups[0].active) {
        const bool is_repeat =
            app->has_last_reposition_key_time &&
            (uint32_t)(time - app->last_reposition_key_time) < 500;
        app->has_last_reposition_key_time = true;
        app->last_reposition_key_time = time;
        if (is_repeat) {
            return;
        }
        reposition_popup(app);
    }
}

static void keyboard_modifiers(void *data, struct wl_keyboard *keyboard,
                               uint32_t serial, uint32_t mods_depressed,
                               uint32_t mods_latched, uint32_t mods_locked,
                               uint32_t group)
{
    (void)data;
    (void)keyboard;
    (void)serial;
    (void)mods_depressed;
    (void)mods_latched;
    (void)mods_locked;
    (void)group;
}

static void keyboard_repeat_info(void *data, struct wl_keyboard *keyboard,
                                 int32_t rate, int32_t delay)
{
    (void)data;
    (void)keyboard;
    (void)rate;
    (void)delay;
}

static const struct wl_keyboard_listener keyboard_listener = {
    .keymap = keyboard_keymap,
    .enter = keyboard_enter,
    .leave = keyboard_leave,
    .key = keyboard_key,
    .modifiers = keyboard_modifiers,
    .repeat_info = keyboard_repeat_info,
};

static void pointer_enter(void *data, struct wl_pointer *pointer, uint32_t serial,
                          struct wl_surface *surface, wl_fixed_t x, wl_fixed_t y)
{
    (void)pointer;
    (void)serial;
    struct app *app = data;
    app->pointer_surface = surface;
    app->pointer_x = wl_fixed_to_double(x);
    app->pointer_y = wl_fixed_to_double(y);
}

static void pointer_leave(void *data, struct wl_pointer *pointer, uint32_t serial,
                          struct wl_surface *surface)
{
    (void)pointer;
    (void)serial;
    struct app *app = data;
    if (app->pointer_surface == surface) {
        app->pointer_surface = NULL;
    }
}

static void pointer_motion(void *data, struct wl_pointer *pointer, uint32_t time,
                           wl_fixed_t x, wl_fixed_t y)
{
    (void)pointer;
    (void)time;
    struct app *app = data;
    app->pointer_x = wl_fixed_to_double(x);
    app->pointer_y = wl_fixed_to_double(y);
}

static void pointer_button(void *data, struct wl_pointer *pointer, uint32_t serial,
                           uint32_t time, uint32_t button, uint32_t state)
{
    (void)pointer;
    (void)time;
    struct app *app = data;
    if (button != BTN_LEFT || state != WL_POINTER_BUTTON_STATE_PRESSED) {
        return;
    }

    if (app->pointer_surface == app->main_surface) {
        fprintf(stderr, "Main surface click at %.0f,%.0f on %dx%d\n",
                app->pointer_x, app->pointer_y,
                app->main_width, app->main_height);
    }

    if (app->pointer_surface == app->main_surface &&
        app->pointer_x >= MAIN_BUTTON_X &&
        app->pointer_x <= MAIN_BUTTON_X + 250 &&
        app->pointer_y >= MAIN_BUTTON_Y &&
        app->pointer_y <= MAIN_BUTTON_Y + 58 &&
        !app->popups[0].active) {
        app->popup_anchor_x = MAIN_BUTTON_X;
        app->popup_anchor_y = MAIN_BUTTON_Y;
        open_popup(app, 0, app->main_xdg_surface, serial);
        return;
    }

    if (app->pointer_surface == app->main_surface &&
        app->pointer_x >= EDGE_BUTTON_X(app->main_width) &&
        app->pointer_x <= EDGE_BUTTON_X(app->main_width) + 250 &&
        app->pointer_y >= EDGE_BUTTON_Y(app->main_height) &&
        app->pointer_y <= EDGE_BUTTON_Y(app->main_height) + 58 &&
        !app->popups[0].active) {
        app->popup_anchor_x = EDGE_BUTTON_X(app->main_width);
        app->popup_anchor_y = EDGE_BUTTON_Y(app->main_height);
        open_popup(app, 0, app->main_xdg_surface, serial);
        return;
    }

    if (app->pointer_surface == app->main_surface &&
        app->pointer_x >= app->main_width - 30 &&
        app->pointer_y >= app->main_height - 30 &&
        !app->popups[0].active) {
        fprintf(stderr, "Requested bottom-right xdg_toplevel resize\n");
        xdg_toplevel_resize(app->toplevel, app->seat, serial,
                            XDG_TOPLEVEL_RESIZE_EDGE_BOTTOM_RIGHT);
        return;
    }

    if (app->pointer_surface == app->main_surface &&
        app->popups[0].active) {
        fprintf(stderr, "Dismissed popup after click on its parent surface\n");
        close_popup_tree(app, 0);
        return;
    }

    if (app->popups[0].active &&
        app->pointer_surface == app->popups[0].surface) {
        if (app->pointer_y >= 45 && app->pointer_y <= 83) {
            open_popup(app, 1, app->popups[0].xdg_surface, serial);
        } else if (app->pointer_y >= 92 && app->pointer_y <= 130) {
            reposition_popup(app);
        }
        return;
    }

    if (app->popups[1].active &&
        app->pointer_surface == app->popups[1].surface) {
        close_popup_tree(app, 1);
    }
}

static void pointer_axis(void *data, struct wl_pointer *pointer, uint32_t time,
                         uint32_t axis, wl_fixed_t value)
{
    (void)data;
    (void)pointer;
    (void)time;
    (void)axis;
    (void)value;
}

static void pointer_frame(void *data, struct wl_pointer *pointer)
{
    (void)data;
    (void)pointer;
}

static void pointer_axis_source(void *data, struct wl_pointer *pointer,
                                uint32_t axis_source)
{
    (void)data;
    (void)pointer;
    (void)axis_source;
}

static void pointer_axis_stop(void *data, struct wl_pointer *pointer,
                              uint32_t time, uint32_t axis)
{
    (void)data;
    (void)pointer;
    (void)time;
    (void)axis;
}

static void pointer_axis_discrete(void *data, struct wl_pointer *pointer,
                                  uint32_t axis, int32_t discrete)
{
    (void)data;
    (void)pointer;
    (void)axis;
    (void)discrete;
}

static void pointer_axis_value120(void *data, struct wl_pointer *pointer,
                                  uint32_t axis, int32_t value120)
{
    (void)data;
    (void)pointer;
    (void)axis;
    (void)value120;
}

static const struct wl_pointer_listener pointer_listener = {
    .enter = pointer_enter,
    .leave = pointer_leave,
    .motion = pointer_motion,
    .button = pointer_button,
    .axis = pointer_axis,
    .frame = pointer_frame,
    .axis_source = pointer_axis_source,
    .axis_stop = pointer_axis_stop,
    .axis_discrete = pointer_axis_discrete,
    .axis_value120 = pointer_axis_value120,
};

static void seat_capabilities(void *data, struct wl_seat *seat, uint32_t capabilities)
{
    struct app *app = data;
    if ((capabilities & WL_SEAT_CAPABILITY_POINTER) && !app->pointer) {
        app->pointer = wl_seat_get_pointer(seat);
        wl_pointer_add_listener(app->pointer, &pointer_listener, app);
    } else if (!(capabilities & WL_SEAT_CAPABILITY_POINTER) && app->pointer) {
        wl_pointer_destroy(app->pointer);
        app->pointer = NULL;
    }
    if ((capabilities & WL_SEAT_CAPABILITY_KEYBOARD) && !app->keyboard) {
        app->keyboard = wl_seat_get_keyboard(seat);
        wl_keyboard_add_listener(app->keyboard, &keyboard_listener, app);
    } else if (!(capabilities & WL_SEAT_CAPABILITY_KEYBOARD) && app->keyboard) {
        wl_keyboard_destroy(app->keyboard);
        app->keyboard = NULL;
        app->keyboard_surface = NULL;
    }
}

static void seat_name(void *data, struct wl_seat *seat, const char *name)
{
    (void)data;
    (void)seat;
    (void)name;
}

static const struct wl_seat_listener seat_listener = {
    .capabilities = seat_capabilities,
    .name = seat_name,
};

static void wm_base_ping(void *data, struct xdg_wm_base *wm_base, uint32_t serial)
{
    (void)data;
    xdg_wm_base_pong(wm_base, serial);
}

static const struct xdg_wm_base_listener wm_base_listener = {
    .ping = wm_base_ping,
};

static void toplevel_configure(void *data, struct xdg_toplevel *toplevel,
                               int32_t width, int32_t height,
                               struct wl_array *states)
{
    (void)toplevel;
    (void)states;
    struct app *app = data;
    if (width > 0) {
        app->main_width = width;
    }
    if (height > 0) {
        app->main_height = height;
    }
    if (width > 0 || height > 0) {
        fprintf(stderr, "Toplevel configured to %dx%d\n",
                app->main_width, app->main_height);
    }
}

static void toplevel_close(void *data, struct xdg_toplevel *toplevel)
{
    (void)toplevel;
    ((struct app *)data)->running = false;
}

static void toplevel_configure_bounds(void *data, struct xdg_toplevel *toplevel,
                                      int32_t width, int32_t height)
{
    (void)data;
    (void)toplevel;
    (void)width;
    (void)height;
}

static void toplevel_wm_capabilities(void *data, struct xdg_toplevel *toplevel,
                                     struct wl_array *capabilities)
{
    (void)data;
    (void)toplevel;
    (void)capabilities;
}

static const struct xdg_toplevel_listener toplevel_listener = {
    .configure = toplevel_configure,
    .close = toplevel_close,
    .configure_bounds = toplevel_configure_bounds,
    .wm_capabilities = toplevel_wm_capabilities,
};

static void registry_global(void *data, struct wl_registry *registry,
                            uint32_t name, const char *interface, uint32_t version)
{
    struct app *app = data;
    if (strcmp(interface, wl_compositor_interface.name) == 0) {
        app->compositor = wl_registry_bind(registry, name, &wl_compositor_interface,
                                           version < 4 ? version : 4);
    } else if (strcmp(interface, wl_shm_interface.name) == 0) {
        app->shm = wl_registry_bind(registry, name, &wl_shm_interface, 1);
    } else if (strcmp(interface, wl_seat_interface.name) == 0) {
        app->seat = wl_registry_bind(registry, name, &wl_seat_interface, 1);
        wl_seat_add_listener(app->seat, &seat_listener, app);
    } else if (strcmp(interface, xdg_wm_base_interface.name) == 0) {
        app->wm_base = wl_registry_bind(registry, name, &xdg_wm_base_interface,
                                        version < 3 ? version : 3);
        xdg_wm_base_add_listener(app->wm_base, &wm_base_listener, app);
    }
}

static void registry_remove(void *data, struct wl_registry *registry, uint32_t name)
{
    (void)data;
    (void)registry;
    (void)name;
}

static const struct wl_registry_listener registry_listener = {
    .global = registry_global,
    .global_remove = registry_remove,
};

static void destroy_app(struct app *app)
{
    close_popup_tree(app, 0);
    if (app->toplevel) {
        xdg_toplevel_destroy(app->toplevel);
    }
    if (app->main_xdg_surface) {
        xdg_surface_destroy(app->main_xdg_surface);
    }
    if (app->main_surface) {
        wl_surface_destroy(app->main_surface);
    }
    retire_buffer(app->main_buffer);
    if (app->pointer) {
        wl_pointer_destroy(app->pointer);
    }
    if (app->keyboard) {
        wl_keyboard_destroy(app->keyboard);
    }
    if (app->seat) {
        wl_seat_destroy(app->seat);
    }
    if (app->wm_base) {
        xdg_wm_base_destroy(app->wm_base);
    }
    if (app->shm) {
        wl_shm_destroy(app->shm);
    }
    if (app->compositor) {
        wl_compositor_destroy(app->compositor);
    }
    if (app->registry) {
        wl_registry_destroy(app->registry);
    }
    for (struct shm_buffer *buffer = app->buffers; buffer; buffer = buffer->next) {
        if (buffer->buffer) {
            wl_buffer_destroy(buffer->buffer);
            buffer->buffer = NULL;
        }
    }
    wl_display_disconnect(app->display);

    while (app->buffers) {
        struct shm_buffer *buffer = app->buffers;
        app->buffers = buffer->next;
        munmap(buffer->data, buffer->size);
        free(buffer);
    }
}

int main(int argc, char **argv)
{
    bool test_size_hints = false;
    if (argc == 2 && strcmp(argv[1], "--test-size-hints") == 0) {
        test_size_hints = true;
    } else if (argc != 1) {
        fprintf(stderr, "Usage: %s [--test-size-hints]\n", argv[0]);
        return EXIT_FAILURE;
    }

    struct app app = {
        .running = true,
        .main_width = WINDOW_WIDTH,
        .main_height = WINDOW_HEIGHT,
    };
    app.display = wl_display_connect(NULL);
    if (!app.display) {
        fprintf(stderr, "Could not connect to Wayland display\n");
        return EXIT_FAILURE;
    }

    app.registry = wl_display_get_registry(app.display);
    wl_registry_add_listener(app.registry, &registry_listener, &app);
    if (wl_display_roundtrip(app.display) < 0 ||
        !app.compositor || !app.shm || !app.seat || !app.wm_base) {
        fprintf(stderr, "Compositor is missing required Wayland globals\n");
        destroy_app(&app);
        return EXIT_FAILURE;
    }

    app.main_surface = wl_compositor_create_surface(app.compositor);
    app.main_xdg_surface = xdg_wm_base_get_xdg_surface(app.wm_base, app.main_surface);
    xdg_surface_add_listener(app.main_xdg_surface, &main_xdg_surface_listener, &app);
    app.toplevel = xdg_surface_get_toplevel(app.main_xdg_surface);
    xdg_toplevel_add_listener(app.toplevel, &toplevel_listener, &app);
    xdg_toplevel_set_title(app.toplevel, "Smithay xdg_popup demo");
    xdg_toplevel_set_app_id(app.toplevel, "flowork-xdg-popup-demo");
    if (test_size_hints) {
        xdg_toplevel_set_min_size(app.toplevel, 1100, 240);
        xdg_toplevel_set_max_size(app.toplevel, 1200, 650);
        fprintf(stderr, "Requested resize hints: min 1100x240, max 1200x650\n");
    } else {
        xdg_toplevel_set_min_size(app.toplevel, 320, 240);
    }
    wl_surface_commit(app.main_surface);

    int status = EXIT_SUCCESS;
    while (app.running) {
        if (wl_display_dispatch(app.display) == -1) {
            perror("dispatch Wayland events");
            status = EXIT_FAILURE;
            break;
        }
    }

    destroy_app(&app);
    return status;
}
