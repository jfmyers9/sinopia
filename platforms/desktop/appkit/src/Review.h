// File picking and comparison UI. File I/O and decisions stay in Rust.
static void chooseBackup(BOOL restore) {
    NSSavePanel *panel;
    if (restore) {
        NSOpenPanel *open = NSOpenPanel.openPanel;
        open.canChooseDirectories = NO;
        open.allowsMultipleSelection = NO;
        panel = open;
        panel.message = @"Review a trusted Sinopia backup before restoring it to a clean profile.";
        panel.prompt = @"Review";
    } else {
        panel = NSSavePanel.savePanel;
        panel.nameFieldStringValue = @"Sinopia.sinopia-backup";
        panel.message = @"Use a new filename. The backup contains private notes, reading history and local paths in plain form. Store it somewhere private. Books and accounts are excluded.";
        panel.prompt = @"Back Up";
    }
    [app emit:@"pause" value:@""];
    [panel beginSheetModalForWindow:app.window completionHandler:^(NSModalResponse result) {
        [app emit:@"resume" value:@""];
        if (result == NSModalResponseOK && panel.URL.fileURL && panel.URL.path.length)
            [app emit:restore ? @"inspect-backup" : @"create-backup" value:panel.URL.path];
    }];
}

@interface SinopiaReview : NSPanel
@property NSTextField *heading, *detail;
@property NSArray<NSScrollView *> *columns;
@property NSArray<NSButton *> *actions;
@property NSSegmentedControl *choices;
@end

@implementation SinopiaReview
- (void)press:(NSControl *)sender {
    if (!sender.enabled || sender.hidden) return;
    if (sender == self.choices && (self.choices.selectedSegment < 0 ||
        ![self.choices isEnabledForSegment:self.choices.selectedSegment])) return;
    NSInteger index = sender == self.choices ? 5 + self.choices.selectedSegment : sender.tag;
    for (NSButton *button in self.actions) button.enabled = NO;
    self.choices.enabled = NO;
    [app emit:@"review-action" value:@(index).stringValue];
}
- (void)cancelOperation:(id)sender {
    NSButton *cancel = self.actions.firstObject;
    if (!cancel.hidden && cancel.enabled) [self press:cancel];
}
- (void)build {
    self.heading = [NSTextField labelWithString:@""];
    self.heading.font = [NSFont boldSystemFontOfSize:19];
    self.heading.frame = NSMakeRect(22, 406, 636, 26);
    self.detail = [NSTextField wrappingLabelWithString:@""];
    self.detail.frame = NSMakeRect(22, 359, 636, 42);
    self.detail.textColor = NSColor.secondaryLabelColor;
    [self.contentView addSubview:self.heading];
    [self.contentView addSubview:self.detail];
    NSMutableArray *columns = [NSMutableArray array];
    for (NSInteger i = 0; i < 3; i++) {
        NSScrollView *scroll = [NSTextView scrollableTextView];
        scroll.borderType = NSBezelBorder;
        NSTextView *text = scroll.documentView;
        text.editable = NO;
        text.selectable = YES;
        text.textContainerInset = NSMakeSize(8, 8);
        text.font = [NSFont systemFontOfSize:14];
        [columns addObject:scroll];
        [self.contentView addSubview:scroll];
    }
    self.columns = columns;
    self.choices = [NSSegmentedControl segmentedControlWithLabels:
        @[@"Keep Saved", @"Keep Interrupted", @"Use Mark Only", @"Remove"]
        trackingMode:NSSegmentSwitchTrackingSelectOne target:self action:@selector(press:)];
    self.choices.frame = NSMakeRect(19, 66, 642, 32);
    self.choices.accessibilityLabel = @"Passage to keep";
    self.choices.accessibilityHelp = @"Choose one version for this passage. Review all choices before saving.";
    [self.contentView addSubview:self.choices];
    NSMutableArray *actions = [NSMutableArray array];
    for (NSInteger i = 0; i < 5; i++) {
        NSButton *b = [NSButton buttonWithTitle:@"" target:self action:@selector(press:)];
        b.tag = i;
        [self.contentView addSubview:b];
        [actions addObject:b];
    }
    self.actions = actions;
}
- (void)displayFields:(const char *const *)fields options:(uint32_t)mask selected:(NSUInteger)selected {
    BOOL changed = ![self.heading.stringValue isEqual:@(fields[0])] ||
                   ![self.detail.stringValue isEqual:@(fields[1])];
    self.heading.stringValue = @(fields[0]);
    self.title = self.heading.stringValue;
    self.heading.toolTip = self.title;
    self.detail.stringValue = @(fields[1]);
    self.detail.toolTip = self.detail.stringValue;
    // Keep comparison content ahead of decisions in keyboard and AX order.
    NSMutableArray<NSView *> *order = [NSMutableArray array];
    NSMutableArray *children = [NSMutableArray arrayWithObjects:self.heading, self.detail, nil];
    for (NSInteger i = 0; i < 3; i++) {
        NSScrollView *scroll = self.columns[i];
        scroll.hidden = !mask && i > 0;
        scroll.frame = mask ? NSMakeRect(22 + 215*i, 105, 206, 252) : NSMakeRect(22, 66, 636, 291);
        NSTextView *text = scroll.documentView;
        text.accessibilityLabel = mask ? @[@"Saved", @"Interrupted", @"Current exchange"][i] : self.title;
        if (!scroll.hidden) {
            [order addObject:text];
            [children addObject:scroll];
        }
        NSString *body = @(fields[2+i]);
        if (![text.string isEqual:body]) {
            text.string = body;
            text.selectedRange = NSMakeRange(0, 0);
            [text scrollRangeToVisible:text.selectedRange];
            if (self.visible && !scroll.hidden)
                NSAccessibilityPostNotification(text, NSAccessibilityValueChangedNotification);
        }
    }
    self.choices.hidden = !mask;
    self.choices.enabled = YES;
    for (NSInteger i = 0; i < 4; i++)
        [self.choices setEnabled:(mask & (1u << i)) != 0 forSegment:i];
    self.choices.selectedSegment = mask ? (NSInteger)selected : -1;
    if (mask) {
        [order addObject:self.choices];
        [children addObject:self.choices];
    }
    CGFloat right = 666;
    for (NSInteger i = 4; i >= 0; i--) {
        NSButton *button = self.actions[i];
        button.title = @(fields[5+i]);
        button.hidden = !button.title.length;
        button.enabled = !button.hidden;
        button.keyEquivalent = i == 0 && !button.hidden ? @"\e" : @"";
        [button sizeToFit];
        CGFloat width = MAX(94, button.frame.size.width);
        button.frame = NSMakeRect(i ? right - width : 14, 15, width, 34);
        if (!button.hidden) right -= width + 4;
    }
    for (NSButton *button in self.actions) {
        if (button.hidden) continue;
        [children addObject:button];
        [order addObject:button];
    }
    self.contentView.accessibilityChildrenInNavigationOrder = children;
    self.initialFirstResponder = order.firstObject;
    for (NSUInteger i = 0; i < order.count; i++)
        order[i].nextKeyView = order[(i + 1) % order.count];
    if (self.visible && changed) {
        [self makeFirstResponder:order.firstObject];
        NSAccessibilityPostNotification(self.contentView, NSAccessibilityLayoutChangedNotification);
        // Describe the stage, leaving personal notes for explicit exploration.
        NSString *status = mask ? self.detail.stringValue : self.title;
        if (status.length && self.isKeyWindow)
            NSAccessibilityPostNotificationWithUserInfo(NSApp, NSAccessibilityAnnouncementRequestedNotification,
                @{NSAccessibilityAnnouncementKey:status, NSAccessibilityPriorityKey:@(NSAccessibilityPriorityMedium)});
    }
}
@end

bool sinopia_review(const char *const *fields, uint32_t mask, NSUInteger selected) {
    if (!app.window || (mask && selected >= 4)) return false;
    NSWindow *current = app.window.attachedSheet;
    if (current && ![current isKindOfClass:SinopiaReview.class]) return false;
    SinopiaReview *panel = (SinopiaReview *)current;
    if (!panel) {
        panel = [[SinopiaReview alloc] initWithContentRect:NSMakeRect(0,0,680,450)
            styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
        [panel build];
    }
    [panel displayFields:fields options:mask selected:selected];
    if (!current) {
        [app emit:@"pause" value:@""];
        [app.window beginSheet:panel completionHandler:^(NSModalResponse __unused result) {
            [app emit:@"resume" value:@""];
        }];
    }
    return true;
}
void sinopia_close_review(void) {
    NSWindow *panel = app.window.attachedSheet;
    if ([panel isKindOfClass:SinopiaReview.class]) [app.window endSheet:panel];
}
void sinopia_request_recovery(void) {
    if (NSThread.isMainThread && app.window && !app.window.attachedSheet)
        [app emit:@"recover-notes" value:@""];
}
