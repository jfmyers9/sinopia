// Included once by AppKit.m, beside the application callback. A transparent
// view adds a native group beside the footer without intercepting winit input.
#pragma once

typedef struct {
    const uint8_t *text;
    size_t length;
    double rect[4];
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

@interface SinopiaAXPage : NSView
@property BOOL shelf;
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
- (NSString *)accessibilityHelp {
    return self.isAccessibilitySelected ? @"Current paragraph" : nil;
}
@end

// Reject actions held by a client after the originating page was replaced.
static void sinopiaAXActions(SinopiaAXPage *page) {
    if (@available(macOS 10.13, *)) {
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

void sinopia_accessibility(uint32_t mode, const char *heading,
                           const SinopiaAXItem *items, size_t count, size_t selected) {
    if (!NSThread.isMainThread) return;
    NSView *host = app.window.contentView;
    SinopiaAXPage *page = sinopiaPage;
    if (!host || page.superview != host || (mode != 1 && mode != 2)) {
        if (page) {
            [page removeFromSuperview];
            page.rows = nil;
            sinopiaPage = nil;
            if (host) NSAccessibilityPostNotification(host, NSAccessibilityLayoutChangedNotification);
        }
        if (!host || (mode != 1 && mode != 2)) return;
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
    BOOL shelf = mode == 1;
    NSString *title = @(heading);
    NSMutableArray *labels = [NSMutableArray arrayWithCapacity:count];
    for (size_t i = 0; i < count; i++) {
        [labels addObject:[[NSString alloc] initWithBytes:items[i].text
            length:items[i].length encoding:NSUTF8StringEncoding] ?: @""];
    }
    BOOL replace = page.shelf != shelf || ![page.labels isEqual:labels] ||
                   ![page.accessibilityLabel isEqual:title];
    BOOL moved = page.selected != selected;
    page.selected = selected;
    if (replace) {
        page.generation++;
        page.rows = nil;
        page.shelf = shelf;
        page.accessibilityLabel = title;
        page.labels = labels;
        NSMutableArray *rows = [NSMutableArray arrayWithCapacity:count];
        for (size_t i = 0; i < count; i++) {
            SinopiaAXRow *row = shelf ? [SinopiaAXBook new] : [SinopiaAXParagraph new];
            row.index = i;
            row.page = page;
            row.accessibilityRole = shelf ? NSAccessibilityButtonRole : NSAccessibilityStaticTextRole;
            [rows addObject:row];
        }
        page.rows = rows;
        sinopiaAXActions(page);
    }
    for (size_t i = 0; i < count; i++) {
        page.rows[i].fraction = sinopiaAXFraction(items[i].rect, i, count);
    }
    if (replace) NSAccessibilityPostNotification(page, NSAccessibilityLayoutChangedNotification);
    if (replace || moved) {
        NSAccessibilityPostNotification(page, NSAccessibilitySelectedChildrenChangedNotification);
        if (selected < count && page.rows[selected].isAccessibilityFocused) {
            NSAccessibilityPostNotification(page.rows[selected],
                                            NSAccessibilityFocusedUIElementChangedNotification);
        }
    }
}
