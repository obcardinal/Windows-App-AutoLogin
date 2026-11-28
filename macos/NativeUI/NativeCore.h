#import <AppKit/AppKit.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

bool waal_native_start_controls(void);
// Borrowed bytes in the executable, valid for its lifetime.
const uint8_t *waal_ui_asset(const char *name, size_t *length);
typedef struct { uint8_t background[3]; uint8_t foreground[3]; } WAALMonogramColors;
WAALMonogramColors waal_monogram_colors(const uint8_t *email, size_t length);
uint8_t waal_command_key(const char *characters, uint16_t scancode);
typedef struct WAALWheel WAALWheel;
enum { WAALWheelTick, WAALWheelStart, WAALWheelMove, WAALWheelEnd };
WAALWheel *waal_wheel_new(void);
void waal_wheel_free(WAALWheel *wheel);
float waal_wheel_step(WAALWheel *wheel, double time, uint8_t phase, bool precise,
                      float x, float y, uint8_t modifiers, bool *needs_frame);
typedef struct WAALEmailHistory WAALEmailHistory;
typedef struct { size_t location; size_t length; } WAALTextRange;
WAALTextRange waal_text_click_selection(const uint8_t *text, size_t size, size_t utf16_offset, bool select_line);
size_t waal_email_cursor_boundary(const uint8_t *text, size_t size, size_t utf16_offset,
                                  bool forward, bool word);
WAALEmailHistory *waal_email_history_new(void);
double waal_email_cluster_fraction(WAALEmailHistory *history, const uint8_t *cluster, size_t size,
                                   size_t scalar_index, float pixels_per_point);
size_t waal_email_cluster_hit(WAALEmailHistory *history, const uint8_t *cluster, size_t size,
                              double fraction, float pixels_per_point);
void waal_email_history_free(WAALEmailHistory *history);
void waal_email_history_free_reply(char *reply);
char *waal_email_history_step(WAALEmailHistory *history, uint8_t operation, double time,
                              const uint8_t *text, size_t size, size_t start, size_t length,
                              bool backward_selection);
double waal_main_window_width(double email_width);
char *waal_native_request(const uint8_t *json, size_t length, uint8_t *password, size_t password_length);
bool waal_open_pending_telegram(const uint8_t *generation, size_t length);
uint64_t waal_telegram_mutation_timeout_ms(void);
uint64_t waal_telegram_refresh_interval_ms(bool failed);
void waal_native_free(char *response);
char *waal_validate_account_input(const uint8_t *json, size_t length);
char *waal_native_bind_shortcuts(bool enabled);
void waal_native_select_lookup(const uint8_t *bytes, size_t length);
bool waal_remote_pc_needs_lookup(const uint8_t *bytes, size_t length);
bool waal_open_capture_preferences(void);
uint8_t waal_shortcut_key(uint16_t code, uint8_t modifiers);
typedef struct WAALDesktopLaunch WAALDesktopLaunch;
char *waal_prepare_desktop(const uint8_t *json, size_t length, WAALDesktopLaunch **plan, bool *needs_editor);
char *waal_open_prepared_desktop(WAALDesktopLaunch *plan);

// Keep password editing in the AppKit field editor. Do not bridge its NSString
// through a Swift String, JSON, process argument, or presentation pipe.
enum { WAALPasswordRevealWidth = 38 };
@interface WAALPasswordField : NSSecureTextField <NSTextViewDelegate>
@end
bool waal_password_command(NSTextView *editor, SEL command);
size_t waal_password_capacity(void);
void waal_normalize_password_field(NSSecureTextField *field);
size_t waal_native_password_length(NSSecureTextField *field);
uint8_t *waal_copy_native_password(NSSecureTextField *field, size_t *length);
static inline void waal_clear_native_password(uint8_t *bytes, size_t size) {
    if (bytes) { memset_s(bytes, size, 0, size); free(bytes); }
}
