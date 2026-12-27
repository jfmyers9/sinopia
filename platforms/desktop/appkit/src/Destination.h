// Rust owns the modal lifetime, validation, navigation and save. Editing and
// cancellation here send actions only, with no additional visibility events.
@interface SinopiaDestination : NSPanel
@property NSTextField *field, *message;
@property NSSegmentedControl *unit;
@property NSButton *go, *cancel;
@end

@implementation SinopiaDestination
- (void)cancelOperation:(id)sender {
    if (!self.cancel.enabled) return;
    self.cancel.enabled = NO;
    self.go.enabled = NO;
    [app emit:@"jump-cancel" value:@""];
}

- (void)submit:(id)sender {
    if (!self.go.enabled) return;
    NSString *text = [self.field.stringValue stringByTrimmingCharactersInSet:
        NSCharacterSet.whitespaceAndNewlineCharacterSet];
    if (self.unit.selectedSegment == 1 && ![text hasSuffix:@"%"])
        text = [text stringByAppendingString:@"%"];
    self.go.enabled = NO;
    [app emit:@"jump-submit" value:text.length > 20 || [text containsString:@"\0"] ? @"" : text];
}

- (BOOL)performKeyEquivalent:(NSEvent *)event {
    if ((event.modifierFlags & NSEventModifierFlagDeviceIndependentFlagsMask) == NSEventModifierFlagCommand
        && self.field.currentEditor && self.field.enabled) {
        NSDictionary *edits = @{@"a": @"selectAll:", @"x": @"cut:", @"c": @"copy:", @"v": @"paste:"};
        NSString *name = edits[event.charactersIgnoringModifiers.lowercaseString];
        if (name) return [NSApp sendAction:NSSelectorFromString(name) to:self.field.currentEditor from:self];
    }
    return [super performKeyEquivalent:event];
}

- (void)build {
    self.title = @"Go to Page or Percentage";
    NSTextField *heading = [NSTextField labelWithString:@"Go to"];
    heading.font = [NSFont boldSystemFontOfSize:18];
    heading.frame = NSMakeRect(22, 184, 355, 25);
    self.unit = [NSSegmentedControl segmentedControlWithLabels:@[@"Page", @"Percentage"]
        trackingMode:NSSegmentSwitchTrackingSelectOne target:nil action:nil];
    self.unit.accessibilityLabel = @"Destination type";
    self.unit.selectedSegment = 0;
    self.unit.frame = NSMakeRect(18, 142, 200, 30);
    self.field = [NSTextField textFieldWithString:@""];
    self.field.accessibilityLabel = @"Page number or percentage";
    self.field.placeholderString = @"12 or 72%";
    self.field.frame = NSMakeRect(227, 146, 151, 24);
    self.field.target = self;
    self.field.action = @selector(submit:);
    self.field.cell.sendsActionOnEndEditing = NO;
    self.message = [NSTextField wrappingLabelWithString:@""];
    self.message.frame = NSMakeRect(22, 116, 356, 22);
    NSTextField *hint = [NSTextField wrappingLabelWithString:
        @"Pages count from the start of the book and change with text size. Percentages follow the text."];
    hint.textColor = NSColor.secondaryLabelColor;
    hint.frame = NSMakeRect(22, 66, 356, 47);
    self.cancel = [NSButton buttonWithTitle:@"Cancel" target:self action:@selector(cancelOperation:)];
    self.cancel.frame = NSMakeRect(194, 13, 99, 34);
    self.cancel.keyEquivalent = @"\e";
    self.go = [NSButton buttonWithTitle:@"Go" target:self action:@selector(submit:)];
    self.go.frame = NSMakeRect(294, 13, 93, 34);
    self.go.keyEquivalent = @"\r";
    for (NSView *view in @[heading,self.unit,self.field,self.message,hint,self.cancel,self.go])
        [self.contentView addSubview:view];
    self.initialFirstResponder = self.field;
}
@end

static void updateDestination(NSString *context, NSString *message) {
    NSWindow *sheet = app.window.attachedSheet;
    if (sheet && ![sheet isKindOfClass:SinopiaDestination.class]) return;
    BOOL busy = [context isEqual:@"jump-busy"];
    if (!busy && ![context isEqual:@"jump"]) {
        if (sheet) [app.window endSheet:sheet];
        return;
    }
    SinopiaDestination *panel = (SinopiaDestination *)sheet;
    if (!panel) {
        panel = [[SinopiaDestination alloc] initWithContentRect:NSMakeRect(0,0,400,226)
            styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
        [panel build];
        [app.window beginSheet:panel completionHandler:nil];
    }
    BOOL focus = !panel.go.enabled && !busy;
    panel.message.stringValue = message;
    panel.field.enabled = panel.unit.enabled = panel.go.enabled = !busy;
    if (focus) [panel.field selectText:nil];
}
