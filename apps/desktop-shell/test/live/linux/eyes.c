#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/extensions/XTest.h>
#include <X11/keysym.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define NEAR 24

/** The monotonic clock in nanoseconds. */
static long long now(void) {
  struct timespec at;
  clock_gettime(CLOCK_MONOTONIC, &at);
  return at.tv_sec * 1000000000LL + at.tv_nsec;
}

/** The colour at a point of the screen, as 0xRRGGBB. */
static unsigned long colour(Display *display, int x, int y) {
  XImage *image = XGetImage(display, DefaultRootWindow(display), x, y, 1, 1, AllPlanes, ZPixmap);
  if (image == NULL) {
    fprintf(stderr, "eyes: no picture at %d,%d\n", x, y);
    exit(1);
  }
  unsigned long seen = XGetPixel(image, 0, 0) & 0xffffff;
  XDestroyImage(image);
  return seen;
}

/** Whether two colours look the same. */
static int alike(unsigned long a, unsigned long b) {
  for (int shift = 0; shift < 24; shift += 8) {
    if (labs((long)((a >> shift) & 255) - (long)((b >> shift) & 255)) > NEAR) return 0;
  }
  return 1;
}

/** Waits until a point looks like a colour or, with `like` 0, no longer does. Output: the time it
 * was seen, or 0. */
static long long seen(Display *display, int x, int y, unsigned long wanted, int like, long ms) {
  long long until = now() + ms * 1000000LL;
  for (;;) {
    int is = alike(colour(display, x, y), wanted);
    long long at = now();
    if (is == like) return at;
    if (at > until) return 0;
  }
}

/** Presses a key and lets go of it. Input: its keysym. Output: the time right before it went down. */
static long long press(Display *display, KeySym sym) {
  KeyCode code = XKeysymToKeycode(display, sym);
  if (code == 0) {
    fprintf(stderr, "eyes: no such key\n");
    exit(1);
  }
  long long at = now();
  XTestFakeKeyEvent(display, code, True, CurrentTime);
  XSync(display, False);
  XTestFakeKeyEvent(display, code, False, CurrentTime);
  XFlush(display);
  return at;
}

/** Writes the whole screen to standard output. Output: 0, or 1 when it could not. */
static int picture(Display *display) {
  int width = DisplayWidth(display, DefaultScreen(display)), height = DisplayHeight(display, DefaultScreen(display));
  XImage *image = XGetImage(display, DefaultRootWindow(display), 0, 0, (unsigned)width, (unsigned)height, AllPlanes, ZPixmap);
  if (image == NULL) return 1;
  printf("P6\n%d %d\n255\n", width, height);
  for (int y = 0; y < height; y += 1) {
    for (int x = 0; x < width; x += 1) {
      unsigned long seen = XGetPixel(image, x, y);
      putchar_unlocked((int)((seen >> 16) & 255));
      putchar_unlocked((int)((seen >> 8) & 255));
      putchar_unlocked((int)(seen & 255));
    }
  }
  XDestroyImage(image);
  return fflush(stdout) == 0 ? 0 : 1;
}

/** Presses keys and the button on an X11 screen and tells when a point of it changed, by one clock.
 * A question a line, answered by two times in nanoseconds, the press and the sight of it or 0: "key
 * NAME X Y MS", after a time of up to 40 ms that differs, "click AX AY X Y R G B MS" at A, "enter X Y
 * R G B MS", and "see X Y R G B MS" with no press. "picture" writes the screen as a pixmap. */
int main(int count, char **words) {
  Display *display = XOpenDisplay(NULL);
  if (display == NULL) {
    fprintf(stderr, "eyes: no display\n");
    return 1;
  }
  if (count > 1 && strcmp(words[1], "picture") == 0) return picture(display);
  char line[256], name[64];
  int ax, ay, x, y, r, g, b;
  long ms;
  while (fgets(line, sizeof line, stdin) != NULL) {
    long long from, to;
    if (sscanf(line, "key %63s %d %d %ld", name, &x, &y, &ms) == 4) {
      unsigned long before = colour(display, x, y);
      nanosleep(&(struct timespec){0, rand() % 40000000L}, NULL);
      from = press(display, XStringToKeysym(name));
      to = seen(display, x, y, before, 0, ms);
    } else if (sscanf(line, "click %d %d %d %d %d %d %d %ld", &ax, &ay, &x, &y, &r, &g, &b, &ms) == 8) {
      XTestFakeMotionEvent(display, -1, ax, ay, CurrentTime);
      XSync(display, False);
      nanosleep(&(struct timespec){0, 100000000}, NULL);
      from = now();
      XTestFakeButtonEvent(display, 1, True, CurrentTime);
      XTestFakeButtonEvent(display, 1, False, CurrentTime);
      XSync(display, False);
      to = seen(display, x, y, (unsigned long)((r << 16) | (g << 8) | b), 1, ms);
    } else if (sscanf(line, "enter %d %d %d %d %d %ld", &x, &y, &r, &g, &b, &ms) == 6) {
      from = press(display, XK_Return);
      to = seen(display, x, y, (unsigned long)((r << 16) | (g << 8) | b), 1, ms);
    } else if (sscanf(line, "see %d %d %d %d %d %ld", &x, &y, &r, &g, &b, &ms) == 6) {
      from = now();
      to = seen(display, x, y, (unsigned long)((r << 16) | (g << 8) | b), 1, ms);
    } else {
      fprintf(stderr, "eyes: not a question: %s", line);
      return 1;
    }
    printf("%lld %lld\n", from, to);
    fflush(stdout);
  }
  return 0;
}
