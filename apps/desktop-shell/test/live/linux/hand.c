#include <stdio.h>
#include <string.h>
#include <time.h>
#include <wayland-client.h>

/** A pointer plugged into a Wayland desk that has none, by the protocol
 * wlr-virtual-pointer-unstable-v1, whose two interfaces are written out below. It stays plugged in
 * until standard input ends. A command a line, each answered by "ok" once the desk took it:
 * "move X Y W H" puts it at a point of a screen of that size, and "down CODE" and "up CODE" press
 * and let go of a button by its kernel number. */

static const struct wl_interface pointer_interface;
static const struct wl_interface *nothing[5];
static const struct wl_interface *made[] = {&wl_seat_interface, &pointer_interface};

static const struct wl_message pointer_requests[] = {
    {"motion", "uff", nothing},     {"motion_absolute", "uuuuu", nothing}, {"button", "uuu", nothing},
    {"axis", "uuf", nothing},       {"frame", "", nothing},                {"axis_source", "u", nothing},
    {"axis_stop", "uu", nothing},   {"axis_discrete", "uufi", nothing},    {"destroy", "", nothing},
};
static const struct wl_interface pointer_interface = {"zwlr_virtual_pointer_v1", 1, 9, pointer_requests, 0, NULL};

static const struct wl_message manager_requests[] = {
    {"create_virtual_pointer", "?on", made},
    {"destroy", "", nothing},
};
static const struct wl_interface manager_interface = {"zwlr_virtual_pointer_manager_v1", 1, 2, manager_requests, 0, NULL};

enum { CREATE = 0, MOTION_ABSOLUTE = 1, BUTTON = 2, FRAME = 4 };

static struct wl_proxy *manager;

/** Binds the manager when the desk names it. */
static void global(void *data, struct wl_registry *registry, uint32_t name, const char *interface, uint32_t version) {
  (void)data;
  (void)version;
  if (strcmp(interface, manager_interface.name) == 0) manager = wl_registry_bind(registry, name, &manager_interface, 1);
}

/** The desk takes nothing back that this program holds. */
static void gone(void *data, struct wl_registry *registry, uint32_t name) {
  (void)data;
  (void)registry;
  (void)name;
}

static const struct wl_registry_listener listener = {global, gone};

/** The time of an event, in ms of the monotonic clock. */
static uint32_t now(void) {
  struct timespec at;
  clock_gettime(CLOCK_MONOTONIC, &at);
  return (uint32_t)(at.tv_sec * 1000 + at.tv_nsec / 1000000);
}

int main(void) {
  struct wl_display *display = wl_display_connect(NULL);
  if (display == NULL) {
    fprintf(stderr, "hand: no desk\n");
    return 1;
  }
  wl_registry_add_listener(wl_display_get_registry(display), &listener, NULL);
  if (wl_display_roundtrip(display) < 0 || manager == NULL) {
    fprintf(stderr, "hand: the desk takes no virtual pointer\n");
    return 1;
  }
  struct wl_proxy *pointer = wl_proxy_marshal_constructor(manager, CREATE, &pointer_interface, NULL, NULL);
  if (pointer == NULL || wl_display_roundtrip(display) < 0) {
    fprintf(stderr, "hand: no pointer was made\n");
    return 1;
  }
  printf("ok\n");
  fflush(stdout);
  char line[128];
  while (fgets(line, sizeof line, stdin) != NULL) {
    uint32_t x, y, width, height, code;
    if (sscanf(line, "move %u %u %u %u", &x, &y, &width, &height) == 4) {
      wl_proxy_marshal(pointer, MOTION_ABSOLUTE, now(), x, y, width, height);
    } else if (sscanf(line, "down %u", &code) == 1) {
      wl_proxy_marshal(pointer, BUTTON, now(), code, WL_POINTER_BUTTON_STATE_PRESSED);
    } else if (sscanf(line, "up %u", &code) == 1) {
      wl_proxy_marshal(pointer, BUTTON, now(), code, WL_POINTER_BUTTON_STATE_RELEASED);
    } else {
      fprintf(stderr, "hand: not a command: %s", line);
      return 1;
    }
    wl_proxy_marshal(pointer, FRAME);
    if (wl_display_roundtrip(display) < 0) {
      fprintf(stderr, "hand: the desk is gone\n");
      return 1;
    }
    printf("ok\n");
    fflush(stdout);
  }
  return 0;
}
