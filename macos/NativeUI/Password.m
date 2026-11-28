#import "NativeCore.h"

// Match the Rust password editor's UTF-8 limit and its treatment of a multiline
// paste. Normal edits reuse AppKit's string. Only rejected characters require
// a replacement, and the replacement never grows beyond the password limit.
static NSString *boundedPassword(NSString *text, size_t limit, size_t *byteLength) {
    const NSUInteger end = text.length;
    NSMutableString *filtered = nil;
    NSUInteger i = 0, start = 0;
    size_t bytes = 0;
    while (i < end) {
        unichar first = [text characterAtIndex:i];
        BOOL pair = CFStringIsSurrogateHighCharacter(first) && i + 1 < end &&
                    CFStringIsSurrogateLowCharacter([text characterAtIndex:i + 1]);
        if (first == '\r' || first == '\n' ||
            (!pair && (CFStringIsSurrogateHighCharacter(first) || CFStringIsSurrogateLowCharacter(first)))) {
            if (!filtered) filtered = [NSMutableString string];
            if (i > start) [filtered appendString:[text substringWithRange:NSMakeRange(start, i - start)]];
            start = ++i;
            continue;
        }
        size_t width = pair ? 4 : first < 0x80 ? 1 : first < 0x800 ? 2 : 3;
        if (width > limit - bytes) break;
        bytes += width;
        i += pair ? 2 : 1;
    }
    *byteLength = bytes;
    if (!filtered) return i == end ? text : [text substringToIndex:i];
    if (i > start) [filtered appendString:[text substringWithRange:NSMakeRange(start, i - start)]];
    return filtered;
}

static NSString *fieldContents(NSSecureTextField *field) {
    NSText *editor = field.currentEditor;
    return editor ? editor.string : field.stringValue;
}

// The Rust PasswordInput has no AXValue, even while its reveal button is on.
// AppKit's default secure cell exposes a masked character for each character.
@interface WAALPasswordCell : NSSecureTextFieldCell
@end

@implementation WAALPasswordCell
- (NSRect)drawingRectForBounds:(NSRect)bounds {
    bounds.size.width = MAX(0, bounds.size.width - WAALPasswordRevealWidth - 3);
    NSRect rect = [super drawingRectForBounds:bounds];
    CGFloat height = MIN(NSHeight(rect), ceil(self.font.ascender - self.font.descender + self.font.leading));
    rect.origin.y += floor((NSHeight(rect) - height) * 0.5);
    rect.size.height = height;
    return rect;
}

// AppKit passes the entire bounds to the field editor for a borderless
// secure cell. Use the same text rectangle while editing and displaying.
- (void)selectWithFrame:(NSRect)frame inView:(NSView *)view editor:(NSText *)editor
               delegate:(id)delegate start:(NSInteger)start length:(NSInteger)length {
    [super selectWithFrame:[self drawingRectForBounds:frame] inView:view editor:editor
                  delegate:delegate start:start length:length];
}

- (void)editWithFrame:(NSRect)frame inView:(NSView *)view editor:(NSText *)editor
              delegate:(id)delegate event:(NSEvent *)event {
    [super editWithFrame:[self drawingRectForBounds:frame] inView:view editor:editor
                delegate:delegate event:event];
}

- (id)accessibilityValue { return nil; }
- (BOOL)isAccessibilitySelectorAllowed:(SEL)selector {
    return selector != @selector(setAccessibilityValue:) && [super isAccessibilitySelectorAllowed:selector];
}
@end

// Keep NSSecureTextFieldCell's own secure field editor. It supplies secure
// keyboard entry, bullet rendering and suppression of uncommitted IME text.
@implementation WAALPasswordField

+ (Class)cellClass { return WAALPasswordCell.class; }

- (NSArray<NSValue *> *)textView:(NSTextView *)editor
    willChangeSelectionFromCharacterRanges:(NSArray<NSValue *> *)oldRanges
    toCharacterRanges:(NSArray<NSValue *> *)newRanges {
    return @[[NSValue valueWithRange:NSMakeRange(editor.string.length, 0)]];
}

- (BOOL)textView:(NSTextView *)editor shouldChangeTextInRange:(NSRange)range
    replacementString:(NSString *)input {
    // Selection edits and cut cannot erase the draft. Only an explicit
    // backward/forward deletion may remove its final scalar.
    if (!input.length) return NO;
    NSString *original = editor.string;
    size_t limit = waal_password_capacity();
    size_t used = [original lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
    if (used >= limit) return NO;
    size_t added;
    NSString *suffix = boundedPassword(input, limit - used, &added);
    if (!added) return NO;
    if (suffix == input && range.location == original.length && range.length == 0) return YES;
    [editor.textStorage replaceCharactersInRange:NSMakeRange(original.length, 0) withString:suffix];
    editor.selectedRange = NSMakeRange(editor.string.length, 0);
    [editor didChangeText];
    return NO;
}

- (NSUndoManager *)undoManagerForTextView:(NSTextView *)view { return nil; }

@end

bool waal_password_command(NSTextView *editor, SEL command) {
    if (command == @selector(copy:) || command == @selector(cut:) ||
        command == @selector(selectAll:) || command == @selector(undo:) || command == @selector(redo:))
        return true;
    if (command != @selector(deleteBackward:) && command != @selector(deleteForward:) &&
        command != @selector(deleteBackwardByDecomposingPreviousCharacter:) &&
        command != @selector(deleteWordBackward:) && command != @selector(deleteWordForward:) &&
        command != @selector(deleteToBeginningOfLine:) && command != @selector(deleteToEndOfLine:) &&
        command != @selector(deleteToBeginningOfParagraph:) && command != @selector(deleteToEndOfParagraph:))
        return false;
    NSString *text = editor.string;
    NSUInteger end = text.length;
    if (end) {
        NSUInteger len = (end > 1 && CFStringIsSurrogateLowCharacter([text characterAtIndex:end - 1]) &&
                          CFStringIsSurrogateHighCharacter([text characterAtIndex:end - 2])) ? 2 : 1;
        [editor.textStorage replaceCharactersInRange:NSMakeRange(end - len, len) withString:@""];
        editor.selectedRange = NSMakeRange(end - len, 0);
        [editor didChangeText];
    }
    return true;
}

void waal_normalize_password_field(NSSecureTextField *field) {
    NSText *editor = field.currentEditor;
    NSString *original = fieldContents(field);
    size_t bytes;
    NSString *value = boundedPassword(original, waal_password_capacity(), &bytes);
    if (value == original) return;
    if (editor) {
        NSUInteger caret = editor.selectedRange.location;
        editor.string = value;
        editor.selectedRange = NSMakeRange(MIN(caret, value.length), 0);
    } else {
        field.stringValue = value;
    }
}

size_t waal_native_password_length(NSSecureTextField *field) {
    size_t count;
    boundedPassword(fieldContents(field), waal_password_capacity(), &count);
    return count;
}

uint8_t *waal_copy_native_password(NSSecureTextField *field, size_t *length) {
    NSString *text = boundedPassword(fieldContents(field), waal_password_capacity(), length);
    if (!*length) return NULL;
    uint8_t *buffer = malloc(*length);
    if (!buffer) return NULL;
    NSUInteger written = 0;
    if ([text getBytes:buffer maxLength:*length usedLength:&written encoding:NSUTF8StringEncoding
               options:0 range:NSMakeRange(0, text.length) remainingRange:NULL] && written == *length)
        return buffer;
    waal_clear_native_password(buffer, *length);
    return NULL;
}
