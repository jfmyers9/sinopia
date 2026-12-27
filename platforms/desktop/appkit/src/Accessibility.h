// Included once by AppKit.m, beside the application callback. A transparent
// view adds a native group beside the footer without intercepting winit input.
#pragma once

typedef struct {
    const uint8_t *text;
    size_t length;
    double rect[4];
    size_t kind; // 0 text, 1 button, 2 keyboard input, 3 editable note
    const uint8_t *value;
    size_t bytes, start, selectionLength; // UTF-8 size and UTF-16 selection
} SinopiaAXItem;

@class SinopiaAXPage;

@interface SinopiaAXRow : NSAccessibilityElement <NSAccessibilityElement>
@property (weak) SinopiaAXPage *page;
@property NSUInteger index;
@property NSRect fraction;
- (BOOL)current;
@end

@interface SinopiaAXBook : SinopiaAXRow <NSAccessibilityButton>
@end

@interface SinopiaAXParagraph : SinopiaAXRow <NSAccessibilityStaticText>
@end

@interface SinopiaAXField : SinopiaAXParagraph
@property (copy) NSString *text;
@property NSRange selection;
@property BOOL editableSelection;
@end

@interface SinopiaAXPage : NSView
@property (copy) NSString *context;
@property (copy) NSArray<SinopiaAXRow *> *rows;
@property (copy) NSArray<NSString *> *labels;
@property NSUInteger selected, generation;
- (BOOL)active;
@end

@implementation SinopiaAXPage
- (BOOL)isFlipped { return YES; }
// Let AppKit hit-test this view for AX. NSResponder passes ordinary mouse
// events to its next responder (the winit canvas), which keeps keyboard focus.
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return [self.superview acceptsFirstMouse:event]; }
- (BOOL)mouseDownCanMoveWindow { return self.superview.mouseDownCanMoveWindow; }
- (BOOL)active {
    return self.window && self.window == app.window && !self.window.attachedSheet &&
           (!NSApp.modalWindow || NSApp.modalWindow == self.window) &&
           !self.hiddenOrHasHiddenAncestor;
}
- (BOOL)isAccessibilityElement { return self.active; }
- (NSAccessibilityRole)accessibilityRole { return NSAccessibilityGroupRole; }
- (NSArray *)accessibilityChildren { return self.active ? self.rows : @[]; }
- (NSArray *)accessibilityChildrenInNavigationOrder { return self.accessibilityChildren; }
- (NSArray *)accessibilitySelectedChildren {
    return self.active && self.selected < self.rows.count ? @[self.rows[self.selected]] : @[];
}
- (id)accessibilityFocusedUIElement { return self.accessibilitySelectedChildren.firstObject ?: self; }
- (id)accessibilityHitTest:(NSPoint)point {
    if (!self.active) return nil;
    for (SinopiaAXRow *row in self.rows) {
        if (NSPointInRect(point, row.accessibilityFrame)) return row;
    }
    return self;
}
@end

@implementation SinopiaAXRow
- (BOOL)current {
    SinopiaAXPage *page = self.page;
    return page.active && self.index < page.rows.count && page.rows[self.index] == self;
}
- (id)accessibilityParent { return self.page; }
- (BOOL)isAccessibilityElement { return self.current; }
- (BOOL)isAccessibilityEnabled { return self.current; }
- (BOOL)isAccessibilitySelected { return self.current && self.index == self.page.selected; }
- (BOOL)isAccessibilityFocused {
    return self.isAccessibilitySelected && self.page.window.isKeyWindow &&
           self.page.window.firstResponder == self.page.superview;
}
- (NSRect)accessibilityFrame {
    SinopiaAXPage *page = self.page;
    if (!self.current) return NSZeroRect;
    NSSize size = page.bounds.size;
    NSRect r = self.fraction;
    return NSAccessibilityFrameInView(page, NSMakeRect(r.origin.x * size.width,
        r.origin.y * size.height, r.size.width * size.width, r.size.height * size.height));
}
@end

@implementation SinopiaAXBook
- (NSString *)accessibilityLabel {
    return self.current ? self.page.labels[self.index] : nil;
}
- (BOOL)accessibilityPerformPress {
    if (!NSThread.isMainThread || !self.current) return NO;
    app.send("ax-open", @(self.index).stringValue.UTF8String);
    return YES;
}
@end

@implementation SinopiaAXParagraph
- (NSString *)accessibilityValue {
    return self.current ? self.page.labels[self.index] : nil;
}
// NSAccessibility ranges use UTF-16, independently of the book's UTF-8 anchors.
- (NSInteger)accessibilityNumberOfCharacters {
    return self.accessibilityValue.length;
}
- (NSRange)accessibilityVisibleCharacterRange {
    return NSMakeRange(0, self.accessibilityNumberOfCharacters);
}
- (NSString *)accessibilityStringForRange:(NSRange)range {
    NSString *text = self.accessibilityValue;
    if (range.location > text.length || range.length > text.length - range.location) return nil;
    return [text substringWithRange:range];
}
- (NSAttributedString *)accessibilityAttributedStringForRange:(NSRange)range {
    NSString *text = [self accessibilityStringForRange:range];
    return text ? [[NSAttributedString alloc] initWithString:text] : nil;
}
- (NSRange)accessibilityRangeForIndex:(NSInteger)index {
    NSString *text = self.accessibilityValue;
    if (index < 0 || (NSUInteger)index >= text.length) return NSMakeRange(NSNotFound, 0);
    return [text rangeOfComposedCharacterSequenceAtIndex:index];
}
// A snapshot owns the cell frame, not individual glyph positions. Provide
// logical lines and the containing cell to text navigation clients.
- (NSInteger)accessibilityLineForIndex:(NSInteger)index {
    NSString *text = self.accessibilityValue;
    if (!text || index < 0 || (NSUInteger)index > text.length) return NSNotFound;
    NSUInteger start = 0;
    NSInteger line = 0;
    while (start < (NSUInteger)index) {
        NSUInteger end, contents;
        [text getLineStart:NULL end:&end contentsEnd:&contents forRange:NSMakeRange(start, 0)];
        if ((NSUInteger)index < end || contents == end) break;
        start = end;
        line++;
    }
    return line;
}
- (NSRange)accessibilityRangeForLine:(NSInteger)line {
    NSString *text = self.accessibilityValue;
    if (!text || line < 0) return NSMakeRange(NSNotFound, 0);
    NSUInteger start = 0;
    for (NSInteger i = 0; i < line; i++) {
        if (start == text.length) return NSMakeRange(NSNotFound, 0);
        NSUInteger end, contents;
        [text getLineStart:NULL end:&end contentsEnd:&contents forRange:NSMakeRange(start, 0)];
        if (contents == end) return NSMakeRange(NSNotFound, 0);
        start = end;
    }
    return start == text.length ? NSMakeRange(start, 0) : [text lineRangeForRange:NSMakeRange(start, 0)];
}
- (NSRect)accessibilityFrameForRange:(NSRange)range {
    NSString *text = self.accessibilityValue;
    if (!text || range.location > text.length || range.length > text.length - range.location) return NSZeroRect;
    return self.accessibilityFrame;
}
- (NSString *)accessibilityHelp {
    return self.isAccessibilitySelected && [self.page.context isEqual:@"reader"] ? @"Current paragraph" : nil;
}
@end

// Editing stays in the Rust draft and winit keyboard focus stays on the
// canvas. A stale AX object cannot select or replace text in a later note.
@implementation SinopiaAXField
- (NSString *)accessibilityLabel {
    return self.current ? self.page.labels[self.index] : nil;
}
- (NSString *)accessibilityValue { return self.current ? self.text : nil; }
- (BOOL)accessibilityPerformPress {
    if (!NSThread.isMainThread || !self.current) return NO;
    app.send("ax-focus", @(self.index).stringValue.UTF8String);
    return YES;
}
- (void)setAccessibilityFocused:(BOOL)focused {
    if (focused && !self.isAccessibilityFocused) [self accessibilityPerformPress];
}
- (NSRange)accessibilitySelectedTextRange {
    return self.current ? self.selection : NSMakeRange(NSNotFound, 0);
}
- (NSString *)accessibilitySelectedText {
    return [self accessibilityStringForRange:self.accessibilitySelectedTextRange];
}
- (NSInteger)accessibilityInsertionPointLineNumber {
    return self.current ? [self accessibilityLineForIndex:(NSInteger)self.selection.location] : NSNotFound;
}
- (BOOL)canEdit {
    return NSThread.isMainThread && self.editableSelection && self.isAccessibilitySelected;
}
- (BOOL)isAccessibilitySelectorAllowed:(SEL)selector {
    if (selector == @selector(setAccessibilitySelectedTextRange:) ||
        selector == @selector(setAccessibilitySelectedText:)) return self.canEdit;
    if (selector == @selector(setAccessibilityValue:)) return NO;
    return [super isAccessibilitySelectorAllowed:selector];
}
- (void)setAccessibilitySelectedTextRange:(NSRange)range {
    if (!self.canEdit || range.location > self.text.length ||
        range.length > self.text.length - range.location) return;
    NSUInteger end = NSMaxRange(range);
    // Reject half-surrogates and positions inside a composed character.
    if ((range.location < self.text.length &&
        [self.text rangeOfComposedCharacterSequenceAtIndex:range.location].location != range.location) ||
        (end < self.text.length &&
        [self.text rangeOfComposedCharacterSequenceAtIndex:end].location != end)) return;
    NSUInteger startByte = [[self.text substringToIndex:range.location] lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
    NSUInteger endByte = [[self.text substringToIndex:end] lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
    NSString *value = [NSString stringWithFormat:@"%lu:%lu:%lu",
                       (unsigned long)self.index, (unsigned long)startByte, (unsigned long)endByte];
    [app emit:@"ax-set-selection" value:value];
}
- (void)setAccessibilitySelectedText:(NSString *)replacement {
    if (!self.canEdit || ![replacement isKindOfClass:NSString.class] || replacement.length > 4096 ||
        ![replacement canBeConvertedToEncoding:NSUTF8StringEncoding] ||
        [replacement lengthOfBytesUsingEncoding:NSUTF8StringEncoding] > 4096 ||
        [replacement containsString:@"\0"]) return;
    [app emit:@"ax-replace" value:[NSString stringWithFormat:@"%lu:%@", (unsigned long)self.index, replacement]];
}
@end

// Reject actions held by a client after the originating page was replaced.
static void sinopiaAXActions(SinopiaAXPage *page) {
    if (@available(macOS 10.13, *)) {
        if (![page.context isEqual:@"shelf"] && ![page.context isEqual:@"reader"]) {
            page.accessibilityCustomActions = @[];
            return;
        }
        __weak SinopiaAXPage *owner = page;
        NSUInteger snapshot = page.generation;
        NSArray *actions = @[
            [[NSAccessibilityCustomAction alloc] initWithName:@"Previous page" handler:^BOOL {
                if (!NSThread.isMainThread || !owner.active || owner.generation != snapshot) return NO;
                app.send("ax-previous", "");
                return YES;
            }],
            [[NSAccessibilityCustomAction alloc] initWithName:@"Next page" handler:^BOOL {
                if (!NSThread.isMainThread || !owner.active || owner.generation != snapshot) return NO;
                app.send("ax-next", "");
                return YES;
            }]
        ];
        page.accessibilityCustomActions = actions;
        for (SinopiaAXRow *row in page.rows) row.accessibilityCustomActions = actions;
    }
}

static NSRect sinopiaAXFraction(const double *rect, size_t i, size_t count) {
    NSRect value = NSMakeRect(rect[0], rect[1], rect[2], rect[3]);
    if (isfinite(rect[0]) && isfinite(rect[1]) && isfinite(rect[2]) && isfinite(rect[3])) {
        value = NSIntersectionRect(value, NSMakeRect(0, 0, 1, 1));
        if (!NSIsEmptyRect(value)) return value;
    }
    return NSMakeRect(0, (double)i / count, 1, 1.0 / count);
}

// The content view owns the page. Each row has only a weak link back to it.
static __weak SinopiaAXPage *sinopiaPage;

void sinopia_accessibility(const char *context, const char *heading,
                           const SinopiaAXItem *items, size_t count, size_t selected) {
    if (!NSThread.isMainThread) return;
    NSView *host = app.window.contentView;
    SinopiaAXPage *page = sinopiaPage;
    if (!host || page.superview != host || !context[0]) {
        if (page) {
            [page removeFromSuperview];
            page.rows = nil;
            sinopiaPage = nil;
            if (host) NSAccessibilityPostNotification(host, NSAccessibilityLayoutChangedNotification);
        }
        if (!host || !context[0]) return;
        page = [[SinopiaAXPage alloc] initWithFrame:host.bounds];
        page.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
        page.accessibilityIdentifier = @"SinopiaPage";
        page.selected = NSNotFound;
        [host addSubview:page positioned:NSWindowBelow relativeTo:nil];
        sinopiaPage = page;
    }
    if (!app.footer.hidden) [host layoutSubtreeIfNeeded];
    NSRect bounds = host.bounds;
    if (!app.footer.hidden) {
        CGFloat height = MIN(bounds.size.height, NSHeight(app.footer.frame));
        bounds.size.height -= height;
        if (!host.isFlipped) bounds.origin.y += height;
    }
    page.frame = bounds;
    NSString *screen = @(context), *title = @(heading);
    BOOL transition = ![page.context isEqual:screen];
    BOOL moved = page.selected != selected;
    NSMutableArray *labels = [NSMutableArray arrayWithCapacity:count];
    NSMutableArray *rows = [NSMutableArray arrayWithCapacity:count];
    // Preserve a field across keystrokes and incoming search results. The
    // value and caret send their own notifications after publishing.
    NSMutableArray<SinopiaAXField *> *edits = [NSMutableArray array];
    NSMutableArray<SinopiaAXField *> *selections = [NSMutableArray array];
    BOOL headingChanged = ![page.accessibilityLabel isEqual:title];
    BOOL replace = transition || page.rows.count != count || headingChanged;
    for (size_t i = 0; i < count; i++) {
        const SinopiaAXItem *item = &items[i];
        NSString *label = [[NSString alloc] initWithBytes:item->text
            length:item->length encoding:NSUTF8StringEncoding] ?: @"";
        [labels addObject:label];
        SinopiaAXRow *existing = !transition && i < page.rows.count &&
            [page.labels[i] isEqual:label] ? page.rows[i] : nil;
        SinopiaAXRow *row;
        if (item->kind >= 2) {
            BOOL editable = item->kind == 3;
            SinopiaAXField *field = [existing isKindOfClass:SinopiaAXField.class] ? (SinopiaAXField *)existing : nil;
            if (!field || field.editableSelection != editable) {
                field = [SinopiaAXField new];
                field.accessibilityRole = NSAccessibilityTextFieldRole;
                field.editableSelection = editable;
            }
            NSString *text = [[NSString alloc] initWithBytes:item->value
                length:item->bytes encoding:NSUTF8StringEncoding] ?: @"";
            NSRange selection = NSMakeRange(item->start, item->selectionLength);
            if (field == existing) {
                if (![field.text isEqual:text]) [edits addObject:field];
                if (!NSEqualRanges(field.selection, selection)) [selections addObject:field];
            }
            field.text = text;
            field.selection = selection;
            row = field;
        } else if (item->kind == 1) {
            row = !headingChanged && [existing isMemberOfClass:SinopiaAXBook.class] ? existing : [SinopiaAXBook new];
            row.accessibilityRole = NSAccessibilityButtonRole;
        } else {
            row = !headingChanged && [existing isMemberOfClass:SinopiaAXParagraph.class] ? existing : [SinopiaAXParagraph new];
            row.accessibilityRole = NSAccessibilityStaticTextRole;
        }
        row.index = i;
        row.page = page;
        row.fraction = sinopiaAXFraction(item->rect, i, count);
        [rows addObject:row];
        replace |= row != existing;
    }
    BOOL focusChanged = moved || transition || (selected < count &&
        (selected >= page.rows.count || rows[selected] != page.rows[selected]));
    page.selected = selected;
    if (replace) {
        page.generation++;
        page.context = screen;
        page.accessibilityLabel = title;
        page.labels = labels;
        page.rows = rows;
        sinopiaAXActions(page);
    }
    if (!page.active) return;
    if (replace) NSAccessibilityPostNotification(page, NSAccessibilityLayoutChangedNotification);
    for (SinopiaAXField *field in edits)
        NSAccessibilityPostNotification(field, NSAccessibilityValueChangedNotification);
    for (SinopiaAXField *field in selections)
        NSAccessibilityPostNotification(field, NSAccessibilitySelectedTextChangedNotification);
    if (focusChanged) {
        NSAccessibilityPostNotification(page, NSAccessibilitySelectedChildrenChangedNotification);
        if (selected < count && page.rows[selected].isAccessibilityFocused) {
            NSAccessibilityPostNotification(page.rows[selected], NSAccessibilityFocusedUIElementChangedNotification);
        }
    }
    BOOL editing = selected < count && [page.rows[selected] isKindOfClass:SinopiaAXField.class];
    if ((transition || (!editing && headingChanged)) && page.window.isKeyWindow && title.length &&
        ![screen isEqual:@"reader"] && ![screen isEqual:@"shelf"]) {
        NSAccessibilityPostNotificationWithUserInfo(NSApp, NSAccessibilityAnnouncementRequestedNotification,
            @{NSAccessibilityAnnouncementKey: title, NSAccessibilityPriorityKey: @(NSAccessibilityPriorityLow)});
    }
}
