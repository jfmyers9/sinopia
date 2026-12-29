// Private implementation included once in AppKit.m.
#import <stdio.h>

// Called from a worker. A single Darwin operation swaps complete
// resource directories. An unsupported filesystem fails closed.
int sinopia_exchange_directories(const char *a, const char *b) {
    return renamex_np(a, b, RENAME_SWAP);
}

@interface ResourceChoice : NSMenuItem
@property (copy) NSString *token;
@end
@implementation ResourceChoice
@end

@interface ReadingSettings : NSPanel
@property NSButton *reopen, *doneButton;
@property NSTextField *status;
@property NSArray<NSPopUpButton *> *lists;
@property NSArray<NSButton *> *toggles, *additions, *replacements, *removals;
+ (void)present;
@end

@implementation ReadingSettings

- (void)label:(NSString *)title at:(NSInteger)y {
    NSTextField *label = [NSTextField labelWithString:title];
    label.frame = NSMakeRect(14, y, 108, 21);
    label.alignment = NSTextAlignmentRight;
    [self.contentView addSubview:label];
}

- (void)updateToggle:(NSPopUpButton *)list {
    NSButton *button = self.toggles[list.tag];
    button.enabled = list.enabled && list.selectedItem.representedObject != nil;
    button.title = list.selectedItem.tag == 1 ? @"Enable" : @"Disable";
    NSButton *replace = self.replacements[list.tag], *remove = self.removals[list.tag];
    replace.enabled = remove.enabled = button.enabled;
    NSString *resource = [NSString stringWithFormat:@"%@ %@", list.tag ? @"dictionary" : @"font",
                          list.selectedItem.representedObject ?: @""];
    button.accessibilityLabel = [NSString stringWithFormat:@"%@ %@", button.title, resource];
    replace.accessibilityLabel = [@"Replace " stringByAppendingString:resource];
    remove.accessibilityLabel = [@"Remove " stringByAppendingString:resource];
}

- (void)busy:(BOOL)busy message:(NSString *)message {
    self.status.stringValue = message;
    self.status.toolTip = message;
    for (NSButton *button in self.additions) button.enabled = !busy;
    for (NSPopUpButton *list in self.lists) {
        list.enabled = !busy && list.itemArray.firstObject.representedObject != nil;
        [self updateToggle:list];
    }
    self.doneButton.enabled = !busy;
    self.reopen.enabled = !busy;
}

- (void)toggle:(NSButton *)sender {
    NSMenuItem *item = self.lists[sender.tag].selectedItem;
    if (!item.representedObject) return;
    NSString *action = item.tag == 1 ? @"enable-" : @"disable-";
    [self busy:YES message:@"Updating…"];
    [app emit:[action stringByAppendingString:sender.tag ? @"dictionary" : @"font"]
        value:item.representedObject];
}

- (void)installPath:(NSString *)path dictionary:(BOOL)dictionary {
    [self busy:YES message:@"Checking and installing…"];
    [app emit:dictionary ? @"install-dictionary" : @"install-font" value:path];
}

- (void)confirm:(ResourceChoice *)item dictionary:(BOOL)dictionary replacement:(NSString *)path {
    if (!item.token.length || !item.representedObject) return;
    NSString *kind = dictionary ? @"dictionary" : @"font";
    NSString *verb = path ? @"Replace" : @"Remove";
    NSAlert *alert = [NSAlert new];
    alert.messageText = [NSString stringWithFormat:@"%@ the %@ “%@”?", verb, kind, item.representedObject];
    alert.informativeText = path
        ? [NSString stringWithFormat:@"Sinopia will check “%@” before replacing its installed copy. The installed name and enabled state stay the same. The original files stay unchanged.", path.lastPathComponent]
        : @"This deletes only the copy installed in Sinopia. The original files stay unchanged.";
    [alert addButtonWithTitle:@"Cancel"];
    NSButton *confirm = [alert addButtonWithTitle:verb];
    if (@available(macOS 11, *)) confirm.hasDestructiveAction = YES;
    [alert beginSheetModalForWindow:self completionHandler:^(NSModalResponse response) {
        if (response != NSAlertSecondButtonReturn) return;
        NSString *value = [NSString stringWithFormat:@"%@\n%@", item.representedObject, item.token];
        if (path) value = [value stringByAppendingFormat:@"\n%@", path];
        [self busy:YES message:path ? @"Checking and replacing…" : @"Removing installed copy…"];
        [app emit:[(path ? @"replace-" : @"remove-") stringByAppendingString:kind] value:value];
    }];
}

- (void)remove:(NSButton *)sender {
    [self confirm:(ResourceChoice *)self.lists[sender.tag].selectedItem dictionary:sender.tag == 1 replacement:nil];
}

- (void)install:(NSButton *)sender {
    BOOL dictionary = sender.tag == 1;
    BOOL replacing = sender == self.replacements[sender.tag];
    ResourceChoice *item = replacing ? (ResourceChoice *)self.lists[sender.tag].selectedItem : nil;
    NSOpenPanel *picker = [NSOpenPanel openPanel];
    picker.canChooseDirectories = NO;
    picker.canChooseFiles = YES;
    picker.allowsMultipleSelection = NO;
    picker.prompt = replacing ? @"Choose" : @"Install";
    picker.message = dictionary
        ? @"Choose a StarDict .ifo file next to its .idx and .dict or .dict.dz files. Include .syn for synonyms."
        : @"Choose a TrueType or OpenType font to use in Sinopia.";
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    picker.allowedFileTypes = dictionary ? @[@"ifo"] : @[@"ttf", @"otf"];
#pragma clang diagnostic pop
    [picker beginSheetModalForWindow:self completionHandler:^(NSModalResponse response) {
        if (response != NSModalResponseOK || !picker.URL.fileURL || !picker.URL.path.length) return;
        if (replacing) [self confirm:item dictionary:dictionary replacement:picker.URL.path];
        else [self installPath:picker.URL.path dictionary:dictionary];
    }];
}

- (void)finish:(id)sender { [app.window endSheet:self]; }

- (void)setting:(NSControl *)sender {
    if (sender.tag < 2) {
        NSSegmentedControl *choice = (NSSegmentedControl *)sender;
        [app emit:sender.tag ? @"width" : @"theme" value:[choice labelForSegment:choice.selectedSegment]];
    } else if (sender.tag == 4) {
        [self busy:YES message:@"Saving…"];
        [app emit:@"reopen" value:self.reopen.state == NSControlStateValueOn ? @"on" : @"off"];
    } else {
        [app emit:sender.tag == 2 ? @"toolbar" : @"footer" value:@""];
    }
}

- (void)build {
    self.title = @"Reading Settings";
    NSView *view = self.contentView;
    for (NSInteger i = 0; i < 2; i++) {
        NSString *title = i ? @"Page width" : @"Appearance";
        NSInteger y = 490 - 38 * i;
        [self label:title at:y];
        NSArray *values = i ? widths() : themes();
        NSSegmentedControl *choices = [NSSegmentedControl segmentedControlWithLabels:values
            trackingMode:NSSegmentSwitchTrackingSelectOne target:self action:@selector(setting:)];
        choices.tag = i;
        choices.selectedSegment = [values indexOfObject:app.options[i]];
        choices.frame = NSMakeRect(136, y-4, 364, 28);
        choices.accessibilityLabel = title;
        [view addSubview:choices];
    }
    NSArray *names = @[@"Show toolbar", @"Show reading progress", @"Reopen the last book at launch"];
    for (NSInteger i = 0; i < 3; i++) {
        NSButton *check = [NSButton checkboxWithTitle:names[i] target:self action:@selector(setting:)];
        check.tag = 2+i;
        if (i == 2) self.reopen = check;
        else check.state = [app.options[2+i] boolValue] ? NSControlStateValueOn : NSControlStateValueOff;
        check.frame = NSMakeRect(137, 416-i*27, 358, 22);
        [view addSubview:check];
    }
    NSBox *rule = [NSBox new];
    rule.boxType = NSBoxSeparator;
    rule.frame = NSMakeRect(22, 341, 476, 1);
    [view addSubview:rule];
    NSTextField *header = [NSTextField labelWithString:@"Installed in Sinopia"];
    header.font = [NSFont boldSystemFontOfSize:13];
    header.frame = NSMakeRect(24, 307, 450, 21);
    [view addSubview:header];
    NSMutableArray *lists = [NSMutableArray array], *toggles = [NSMutableArray array], *adds = [NSMutableArray array];
    NSMutableArray *replacements = [NSMutableArray array], *removals = [NSMutableArray array];
    for (NSInteger i = 0; i < 2; i++) {
        NSInteger y = 267 - i*82;
        NSString *name = i ? @"Dictionaries" : @"Fonts";
        [self label:name at:y];
        NSPopUpButton *list = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(136, y-4, 258, 28) pullsDown:NO];
        list.tag = i;
        list.target = self;
        list.action = @selector(updateToggle:);
        list.accessibilityLabel = name;
        [lists addObject:list];
        [view addSubview:list];
        NSButton *toggle = [NSButton buttonWithTitle:@"Disable" target:self action:@selector(toggle:)];
        toggle.tag = i;
        toggle.frame = NSMakeRect(136, y-42, 112, 32);
        [toggles addObject:toggle];
        [view addSubview:toggle];
        NSButton *replace = [NSButton buttonWithTitle:@"Replace…" target:self action:@selector(install:)];
        replace.tag = i;
        replace.frame = NSMakeRect(262, y-42, 112, 32);
        [replacements addObject:replace];
        [view addSubview:replace];
        NSButton *remove = [NSButton buttonWithTitle:@"Remove…" target:self action:@selector(remove:)];
        remove.tag = i;
        remove.frame = NSMakeRect(388, y-42, 112, 32);
        [removals addObject:remove];
        [view addSubview:remove];
        NSButton *add = [NSButton buttonWithTitle:@"Install…" target:self action:@selector(install:)];
        add.tag = i;
        add.frame = NSMakeRect(406, y-6, 94, 32);
        add.accessibilityLabel = i ? @"Install dictionary" : @"Install font";
        [adds addObject:add];
        [view addSubview:add];
    }
    self.lists = lists;
    self.toggles = toggles;
    self.additions = adds;
    self.replacements = replacements;
    self.removals = removals;
    self.status = [NSTextField wrappingLabelWithString:@""];
    self.status.frame = NSMakeRect(26, 60, 470, 62);
    self.status.textColor = NSColor.secondaryLabelColor;
    self.status.font = [NSFont systemFontOfSize:12];
    [view addSubview:self.status];
    self.doneButton = [NSButton buttonWithTitle:@"Done" target:self action:@selector(finish:)];
    self.doneButton.frame = NSMakeRect(410, 14, 93, 32);
    self.doneButton.keyEquivalent = @"\r";
    [view addSubview:self.doneButton];
    [self busy:YES message:@"Reading settings…"];
}

+ (void)present {
    if (!app.window || app.window.attachedSheet) return;
    ReadingSettings *sheet = [[self alloc] initWithContentRect:NSMakeRect(0,0,520,536)
        styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
    [sheet build];
    [app emit:@"pause" value:@""];
    [app.window beginSheet:sheet completionHandler:^(NSModalResponse result) {
        (void)result;
        [app emit:@"resume" value:@""];
    }];
    [app emit:@"settings-open" value:@""];
}
@end

static ReadingSettings *currentSettings(void) {
    NSWindow *sheet = app.window.attachedSheet;
    return [sheet isKindOfClass:ReadingSettings.class] ? (ReadingSettings *)sheet : nil;
}

void sinopia_resource_list(bool dictionary, const char *const *names, const char *const *tokens, size_t count, size_t enabled) {
    NSPopUpButton *list = currentSettings().lists[dictionary ? 1 : 0];
    if (!list) return;
    NSString *previous = list.selectedItem.representedObject;
    [list removeAllItems];
    if (!count) [list addItemWithTitle:@"None installed"];
    for (size_t i=0; i<count; i++) {
        NSString *name = @(names[i]);
        NSString *label = i < enabled ? name : [name stringByAppendingString:@" (off)"];
        ResourceChoice *item = [[ResourceChoice alloc] initWithTitle:label action:nil keyEquivalent:@""];
        item.representedObject = name;
        item.token = @(tokens[i]);
        item.tag = i < enabled ? 0 : 1;
        [list.menu addItem:item];
        if (!i || [previous isEqual:name]) [list selectItem:item];
    }
}

void sinopia_settings_ready(bool reopen, const char *message) {
    ReadingSettings *sheet = currentSettings();
    if (!sheet) return;
    sheet.reopen.state = reopen ? NSControlStateValueOn : NSControlStateValueOff;
    [sheet busy:NO message:@(message)];
    NSAccessibilityPostNotification(sheet.status, NSAccessibilityValueChangedNotification);
    NSAccessibilityPostNotificationWithUserInfo(NSApp, NSAccessibilityAnnouncementRequestedNotification,
        @{ NSAccessibilityAnnouncementKey: sheet.status.stringValue,
           NSAccessibilityPriorityKey: @(NSAccessibilityPriorityMedium) });
}
