#include <dlfcn.h>
#include <gdk/gdkwayland.h>
#include <gio/gio.h>
#include <gtk/gtk.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <webkit2/webkit2.h>

/** Loaded into the app under test before its own code. It reads the page and tells where the page
 * is, as files in the folder CA_DRIVE names ask: "N.js" holds the body of a function run in the
 * page and "N.place" asks for the page's place; "N.out" answers each with {"value"} or {"error"}.
 * With CA_DRIVE_MESSAGES set it also keeps a copy of everything that passes between the app and
 * its page, as "way kind length name", a line end, the bytes and a line end. With CA_DRIVE_BAR set
 * GTK draws the window's title bar itself, as it does under GNOME. It changes nothing else, presses
 * nothing, and no program the app starts inherits it. */

#define POLL_MS 20
#define REAL(name) ((typeof(&name))real(#name))

static char *folder;
static FILE *messages;
static GMutex writing;
static gboolean told;
static gboolean bar;

/** The library's own function behind one of the names below. Input: the name. */
static void *real(const char *name) {
  void *found = dlsym(RTLD_NEXT, name);
  if (found == NULL) {
    fprintf(stderr, "drive: no %s\n", name);
    abort();
  }
  return found;
}

/** Whether the Wayland desk draws the title bars, which GTK asks before it draws one. Input: the
 * display. Output: what the desk said, or no when GTK is to draw its own. */
gboolean gdk_wayland_display_prefers_ssd(GdkDisplay *display) {
  return !bar && REAL(gdk_wayland_display_prefers_ssd)(display);
}

/** Keeps one message. Inputs: its way, its kind, its name without spaces, and its bytes. */
static void keep(const char *way, const char *kind, const char *name, const void *bytes, gsize length) {
  if (messages == NULL) return;
  g_mutex_lock(&writing);
  fprintf(messages, "%s %s %zu %s\n", way, kind, (size_t)length, name);
  fwrite(bytes, 1, length, messages);
  fputc('\n', messages);
  fflush(messages);
  g_mutex_unlock(&writing);
}

/** Reads a stream to its end, keeps it, and gives a new one over the same bytes. The one read is
 * let go. Inputs: the stream, which may be null, and the message's way, kind and name. */
static GInputStream *copied(GInputStream *from, const char *way, const char *kind, const char *name) {
  if (messages == NULL || from == NULL) return from;
  GOutputStream *into = g_memory_output_stream_new_resizable();
  GOutputStreamSpliceFlags end = G_OUTPUT_STREAM_SPLICE_CLOSE_TARGET;
  GError *failed = NULL;
  if (g_output_stream_splice(into, from, end, NULL, &failed) < 0) {
    fprintf(stderr, "drive: a %s was not read: %s\n", kind, failed->message);
    abort();
  }
  GBytes *all = g_memory_output_stream_steal_as_bytes(G_MEMORY_OUTPUT_STREAM(into));
  gsize length = 0;
  gconstpointer bytes = g_bytes_get_data(all, &length);
  keep(way, kind, name, bytes == NULL ? "" : bytes, length);
  GInputStream *again = g_memory_input_stream_new_from_bytes(all);
  g_bytes_unref(all);
  g_object_unref(into);
  return again;
}

void webkit_web_view_run_javascript(WebKitWebView *view, const gchar *script, GCancellable *stop,
                                    GAsyncReadyCallback then, gpointer data) {
  keep("to-page", "script", "-", script, strlen(script));
  REAL(webkit_web_view_run_javascript)(view, script, stop, then, data);
}

void webkit_web_view_evaluate_javascript(WebKitWebView *view, const char *script, gssize length,
                                         const char *world, const char *source, GCancellable *stop,
                                         GAsyncReadyCallback then, gpointer data) {
  keep("to-page", "script", "-", script, length < 0 ? strlen(script) : (gsize)length);
  REAL(webkit_web_view_evaluate_javascript)(view, script, length, world, source, stop, then, data);
}

WebKitURISchemeResponse *webkit_uri_scheme_response_new(GInputStream *stream, gint64 length) {
  GInputStream *again = copied(stream, "to-page", "response", "-");
  WebKitURISchemeResponse *made = REAL(webkit_uri_scheme_response_new)(again, length);
  if (again != stream) g_object_unref(again);
  return made;
}

void webkit_uri_scheme_request_finish(WebKitURISchemeRequest *request, GInputStream *stream,
                                      gint64 length, const gchar *type) {
  GInputStream *again = copied(stream, "to-page", "response", "-");
  REAL(webkit_uri_scheme_request_finish)(request, again, length, type);
  if (again != stream) g_object_unref(again);
}

GInputStream *webkit_uri_scheme_request_get_http_body(WebKitURISchemeRequest *request) {
  GInputStream *body = REAL(webkit_uri_scheme_request_get_http_body)(request);
  const gchar *name = webkit_uri_scheme_request_get_uri(request);
  if (body == NULL) keep("from-page", "request", name, "", 0);
  GInputStream *again = copied(body, "from-page", "request", name);
  if (again != body) g_object_unref(body);
  return again;
}

/** Keeps what the page posts to a handler of the app. Inputs: the manager, the message and the
 * handler's name. */
static void posted(WebKitUserContentManager *manager, WebKitJavascriptResult *said, gpointer name) {
  (void)manager;
  char *text = jsc_value_to_string(webkit_javascript_result_get_js_value(said));
  keep("from-page", "handler", name, text, strlen(text));
  g_free(text);
}

gboolean webkit_user_content_manager_register_script_message_handler(WebKitUserContentManager *manager,
                                                                     const gchar *name) {
  if (messages != NULL) {
    char *signal = g_strconcat("script-message-received::", name, NULL);
    g_signal_connect(manager, signal, G_CALLBACK(posted), g_strdup(name));
    g_free(signal);
  }
  return REAL(webkit_user_content_manager_register_script_message_handler)(manager, name);
}

/** Writes one answer whole, under its own name only once it is. Inputs: the question's number,
 * the answer's one key and the JSON or the plain text it holds. */
static void answer(const char *number, const char *key, const char *json, const char *plain) {
  GString *line = g_string_new(NULL);
  g_string_printf(line, "{\"%s\":", key);
  if (plain == NULL) {
    g_string_append(line, json);
  } else {
    g_string_append_c(line, '"');
    for (const unsigned char *at = (const unsigned char *)plain; *at != 0; at += 1) {
      if (*at == '"' || *at == '\\') g_string_append_printf(line, "\\%c", *at);
      else if (*at < 0x20) g_string_append_printf(line, "\\u%04x", *at);
      else g_string_append_c(line, (char)*at);
    }
    g_string_append_c(line, '"');
  }
  g_string_append_c(line, '}');
  char *part = g_strdup_printf("%s/%s.part", folder, number);
  char *whole = g_strdup_printf("%s/%s.out", folder, number);
  if (!g_file_set_contents(part, line->str, (gssize)line->len, NULL) || rename(part, whole) != 0) {
    fprintf(stderr, "drive: %s was not written\n", whole);
  }
  g_free(part);
  g_free(whole);
  g_string_free(line, TRUE);
}

/** Answers a question with what its script gave. Inputs: the page, the end and the number. */
static void ran(GObject *view, GAsyncResult *end, gpointer number) {
  GError *failed = NULL;
  JSCValue *value = webkit_web_view_call_async_javascript_function_finish(WEBKIT_WEB_VIEW(view), end, &failed);
  if (value == NULL) {
    answer(number, "error", NULL, failed->message);
    g_error_free(failed);
  } else {
    char *json = jsc_value_to_json(value, 0);
    answer(number, "value", json == NULL ? "null" : json, NULL);
    g_free(json);
    g_object_unref(value);
  }
  g_free(number);
}

/** The first web view at or below a widget, or null. */
static GtkWidget *page_in(GtkWidget *widget) {
  if (WEBKIT_IS_WEB_VIEW(widget)) return widget;
  if (!GTK_IS_CONTAINER(widget)) return NULL;
  GList *inside = gtk_container_get_children(GTK_CONTAINER(widget));
  GtkWidget *found = NULL;
  for (GList *at = inside; at != NULL && found == NULL; at = at->next) found = page_in(at->data);
  g_list_free(inside);
  return found;
}

/** The app's page, or null while it has none. */
static GtkWidget *page(void) {
  GList *windows = gtk_window_list_toplevels();
  GtkWidget *found = NULL;
  for (GList *at = windows; at != NULL && found == NULL; at = at->next) found = page_in(at->data);
  g_list_free(windows);
  return found;
}

/** Answers with the page's corner in its window and that window's on the screen, where the system
 * tells it, and with the page's size and scale. Inputs: the number and the page. */
static void place(const char *number, GtkWidget *view) {
  GtkWidget *window = gtk_widget_get_toplevel(view);
  int left = 0, top = 0, x = 0, y = 0;
  if (gtk_widget_get_window(window) == NULL || !gtk_widget_translate_coordinates(view, window, 0, 0, &left, &top)) {
    answer(number, "error", NULL, "the page is in no window");
    return;
  }
  gdk_window_get_origin(gtk_widget_get_window(window), &x, &y);
  char *json = g_strdup_printf("{\"left\":%d,\"top\":%d,\"x\":%d,\"y\":%d,\"width\":%d,\"height\":%d,\"scale\":%d}", left, top, x, y,
                               gtk_widget_get_allocated_width(view), gtk_widget_get_allocated_height(view), gtk_widget_get_scale_factor(view));
  answer(number, "value", json, NULL);
  g_free(json);
}

/** Answers each question that came and says once that there is a page. */
static gboolean look(gpointer nothing) {
  (void)nothing;
  GtkWidget *view = page();
  if (view == NULL || webkit_web_view_is_loading(WEBKIT_WEB_VIEW(view))) return G_SOURCE_CONTINUE;
  if (!told) {
    char *ready = g_strconcat(folder, "/ready", NULL);
    told = g_file_set_contents(ready, "1", 1, NULL);
    g_free(ready);
  }
  GDir *asked = g_dir_open(folder, 0, NULL);
  const char *name;
  while (asked != NULL && (name = g_dir_read_name(asked)) != NULL) {
    gboolean script = g_str_has_suffix(name, ".js");
    if (!script && !g_str_has_suffix(name, ".place")) continue;
    char *path = g_build_filename(folder, name, NULL);
    char *number = g_strndup(name, strcspn(name, "."));
    char *body = NULL;
    gboolean read = g_file_get_contents(path, &body, NULL, NULL);
    unlink(path);
    if (!read) {
      answer(number, "error", NULL, "the question was not read");
    } else if (!script) {
      place(number, view);
    } else {
      webkit_web_view_call_async_javascript_function(WEBKIT_WEB_VIEW(view), body, -1, NULL, NULL, NULL, NULL, ran, g_strdup(number));
    }
    g_free(body);
    g_free(number);
    g_free(path);
  }
  if (asked != NULL) g_dir_close(asked);
  return G_SOURCE_CONTINUE;
}

/** Starts answering, with every trace of this library gone from what the app's programs inherit. */
__attribute__((constructor)) static void begin(void) {
  folder = g_strdup(getenv("CA_DRIVE"));
  gboolean keeps = getenv("CA_DRIVE_MESSAGES") != NULL;
  bar = getenv("CA_DRIVE_BAR") != NULL;
  unsetenv("LD_PRELOAD");
  unsetenv("CA_DRIVE");
  unsetenv("CA_DRIVE_MESSAGES");
  unsetenv("CA_DRIVE_BAR");
  if (folder == NULL) return;
  if (keeps) {
    char *kept = g_strconcat(folder, "/messages", NULL);
    messages = fopen(kept, "a");
    g_free(kept);
    if (messages == NULL) abort();
  }
  g_timeout_add(POLL_MS, look, NULL);
}
