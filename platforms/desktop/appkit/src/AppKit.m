// Native window furniture only. All book actions go back through winit.
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

typedef void (*Handler)(const char *, const char *);

@interface Sinopia : NSObject <NSToolbarDelegate, NSMenuItemValidation, NSToolbarItemValidation, NSMenuDelegate>
- (void)emit:(NSString *)name value:(NSString *)value;
@property Handler send;
@property BOOL network;
@property (weak) NSWindow *window;
@property (copy) NSString *context;
@property (copy) NSArray<NSString *> *options;
@property NSView *footer, *welcome;
@property NSStackView *selectionActions;
@property NSLayoutConstraint *normalDetail, *selectedDetail;
@property NSArray<NSButton *> *choices;
@property NSTextField *detail, *percent;
@property NSProgressIndicator *progress;
@property NSToolbar *toolbar;
@property NSMenu *recent, *watched;
@property NSMenuItem *recursive;
@property (copy) NSArray<NSString *> *folders;
@end

static Sinopia *app;
#import "Accessibility.h"
static NSArray *themes(void) { return @[@"System", @"Paper", @"Sepia", @"Dark"]; }
static NSArray *widths(void) { return @[@"Narrow", @"Medium", @"Wide", @"Full"]; }
static NSColor *rgb(uint32_t color) {
    return [NSColor colorWithSRGBRed:(color >> 16) / 255.0 green:((color >> 8) & 255) / 255.0
                              blue:(color & 255) / 255.0 alpha:1];
}

#import "ReadingSettings.h"
#import "Review.h"
#import "Destination.h"

@implementation Sinopia

- (void)emit:(NSString *)name value:(NSString *)value {
    self.send(name.UTF8String, value.UTF8String);
}

- (void)willLaunch:(NSNotification *)notification {
    [NSAppleEventManager.sharedAppleEventManager setEventHandler:self
        andSelector:@selector(openDocuments:reply:) forEventClass:kCoreEventClass andEventID:kAEOpenDocuments];
}

- (void)openDocuments:(NSAppleEventDescriptor *)event reply:(NSAppleEventDescriptor *)reply {
    // Single document window. Do not open and immediately close extra books.
    NSAppleEventDescriptor *list = [event paramDescriptorForKeyword:keyDirectObject];
    for (NSInteger index = 1; index <= list.numberOfItems; index++) {
        NSURL *url = [list descriptorAtIndex:index].fileURLValue;
        if (url.isFileURL && url.path.length) {
            [self emit:@"path" value:url.path];
            break;
        }
    }
}

- (void)openPanel:(NSString *)key {
    BOOL folder = ![key isEqual:@"open"];
    NSOpenPanel *panel = [NSOpenPanel openPanel];
    panel.canChooseDirectories = folder;
    panel.canChooseFiles = !folder;
    panel.allowsMultipleSelection = NO;
    panel.prompt = folder ? @"Choose Library" : @"Open";
    NSString *action = @"path";
    if ([key isEqual:@"watch-folder"]) {
        action = key;
        panel.prompt = @"Watch Folder";
        panel.message = @"Show books from this folder in your library without copying them.";
    } else if ([key isEqual:@"add-book"]) {
        action = key;
        panel.message = @"Choose a library folder for a copy of this book.";
        panel.canCreateDirectories = YES;
    }
    if (!folder) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        panel.allowedFileTypes = @[@"epub", @"txt"];
#pragma clang diagnostic pop
    }
    [self emit:@"pause" value:@""];
    [panel beginSheetModalForWindow:self.window completionHandler:^(NSModalResponse response) {
        [self emit:@"resume" value:@""];
        if (response == NSModalResponseOK && panel.URL.path)
            [self emit:action value:panel.URL.path];
    }];
}

- (void)didLaunch:(NSNotification *)notification {
    // The initial open-documents Apple event has priority over restoration.
    dispatch_async(dispatch_get_main_queue(), ^{ [self emit:@"launch-ready" value:@""]; });
}

- (BOOL)adding { return self.options.count > 11 && [self.options[11] boolValue]; }

- (void)perform:(id)sender {
    NSString *key = [sender isKindOfClass:NSToolbarItem.class] ? [sender itemIdentifier] : [sender representedObject];
    if ([key isEqual:@"add-book"] && self.adding) [self emit:@"cancel-add-book" value:@""];
    else if ([key isEqual:@"open"] || [key isEqual:@"folder"] || [key isEqual:@"watch-folder"] ||
        ([key isEqual:@"add-book"] && ![self.context hasSuffix:@"-shelf"])) [self openPanel:key];
    else if ([key isEqual:@"clear-recent"]) [NSDocumentController.sharedDocumentController clearRecentDocuments:sender];
    else if ([key isEqual:@"settings"]) [ReadingSettings present];
    else if ([key isEqual:@"backup"] || [key isEqual:@"restore"]) chooseBackup([key isEqual:@"restore"]);
    else if ([key isEqual:@"fullscreen"]) [self.window toggleFullScreen:nil];
    else if ([themes() containsObject:key]) [self emit:@"theme" value:key];
    else [self emit:key value:@""];
}

- (void)jumpFromFooter:(id)sender { if ([self enabled:@"goto"]) [self emit:@"goto" value:@""]; }
- (void)lookupPassage:(id)sender { [self emit:@"lookup" value:@""]; }
- (void)copyPassage:(id)sender { [self emit:@"copy" value:@""]; }
- (void)annotatePassage:(id)sender { [self emit:@"annotate" value:@""]; }
- (void)highlightPassage:(id)sender { [self emit:@"highlight" value:@""]; }

- (BOOL)enabled:(NSString *)key {
    if ([key isEqual:@"quit"]) return YES;
    if (!self.window || self.window.attachedSheet) return NO;
    BOOL reading = [self.context hasPrefix:@"book"];
    BOOL library = [self.context isEqual:@"shelf"];
    BOOL finding = [self.context isEqual:@"find"];
    BOOL exporting = [self.context isEqual:@"notebook-export"];
    if ([key isEqual:@"cancel-notebook-export"]) return exporting;
    BOOL notebook = [self.context hasPrefix:@"notebook"] && !exporting;
    BOOL passages = [self.context isEqual:@"passages"];
    if ([key isEqual:@"backup"] || [key isEqual:@"restore"] || [key isEqual:@"recover-notes"])
        return library || notebook || [self.context hasPrefix:@"welcome"];
    if ([key isEqual:@"export-notebook"]) return notebook || passages;
    if ([key isEqual:@"notebook"]) return library;
    if ([key isEqual:@"annotate"]) return reading || passages;
    BOOL note = [self.context isEqual:@"note-edit"];
    if ([@[@"undo", @"redo", @"cut"] containsObject:key]) return note;
    BOOL editing = note || finding || [self.context isEqual:@"notebook-edit"] || [self.context isEqual:@"shelf-edit"] || [self.context isEqual:@"field-edit"];
    if ([key isEqual:@"back"]) return reading || notebook || passages || editing || [self.context isEqual:@"overlay"] || [self.context isEqual:@"illustration"];
    if ([key isEqual:@"add-book"]) return reading || self.adding;
    if ([key isEqual:@"watch-folder"] || [key isEqual:@"recursive"]) return library;
    if ([key isEqual:@"clear-recent"]) return self.recent.numberOfItems > 1;
    if ([key isEqual:@"stats"]) return reading || library;
    if ([key isEqual:@"opds"]) return library || [self.context hasSuffix:@"-shelf"];
    if ([key isEqual:@"sync"]) return library || [self.context hasPrefix:@"book-epub"];
    if ([key isEqual:@"paste"]) return editing;
    if ([key isEqual:@"selectquery"]) return finding || note;
    if ([key isEqual:@"copy"] && note) return YES;
    if ([@[@"rescan", @"grid", @"list", @"details", @"collections", @"devices", @"continue"] containsObject:key]) return library;
    if ([key isEqual:@"search"]) return reading || library || finding || notebook;
    if ([key isEqual:@"findnext"] || [key isEqual:@"findprevious"])
        return (reading || finding) && [self.options[8] boolValue];
    if ([key isEqual:@"copy"] || [key isEqual:@"highlight"]) return reading && [self.options[4] boolValue];
    if ([key isEqual:@"goback"]) return reading && [self.options[6] boolValue];
    if ([key isEqual:@"goforward"]) return reading && [self.options[7] boolValue];
    if ([key isEqual:@"retry"]) return reading && [self.options[10] boolValue];
    if ([@[@"bookmark", @"marks", @"selecttext", @"advanced"] containsObject:key]) return reading;
    if ([key isEqual:@"contents"] || [key isEqual:@"references"]) return [self.context hasPrefix:@"book-epub"];
    if ([self.context isEqual:@"illustration"] && [@[@"larger", @"smaller", @"reset"] containsObject:key]) return YES;
    if ([@[@"goto", @"previous", @"next", @"type", @"lookup", @"larger", @"smaller", @"reset"] containsObject:key])
        return reading;
    return YES;
}

- (BOOL)validateToolbarItem:(NSToolbarItem *)item { return [self enabled:item.itemIdentifier]; }

- (BOOL)validateMenuItem:(NSMenuItem *)item {
    if (item.action == @selector(choosePath:))
        return [self enabled:item.menu == self.recent ? @"open" : @"watch-folder"];
    NSString *key = item.representedObject;
    if ([themes() containsObject:key]) item.state = [key isEqual:self.options[0]];
    if ([key isEqual:@"toolbar"]) item.title = [self.options[2] boolValue] ? @"Hide Toolbar" : @"Show Toolbar";
    if ([key isEqual:@"footer"]) item.title = [self.options[3] boolValue] ? @"Hide Reading Progress" : @"Show Reading Progress";
    if ([key isEqual:@"fullscreen"]) item.title = (self.window.styleMask & NSWindowStyleMaskFullScreen)
        ? @"Exit Full Screen" : @"Enter Full Screen";
    if ([key isEqual:@"add-book"]) item.title = self.adding ? @"Cancel Adding Book" : @"Add Book to Library…";
    if ([key isEqual:@"lookup"]) item.title = [self.options[4] boolValue] ? @"Look Up Selection" : @"Dictionary";
    if ([key isEqual:@"bookmark"]) item.title = [self.options[5] boolValue] ? @"Remove Bookmark" : @"Add Bookmark";
    if ([key isEqual:@"search"]) item.title = [self.context hasPrefix:@"notebook"] ? @"Search Notebook" : [self.context isEqual:@"shelf"] ? @"Search Library" : @"Find in Book";
    BOOL image = [self.context isEqual:@"illustration"];
    if ([key isEqual:@"larger"]) item.title = image ? @"Zoom In" : @"Larger Text";
    if ([key isEqual:@"smaller"]) item.title = image ? @"Zoom Out" : @"Smaller Text";
    if ([key isEqual:@"reset"]) item.title = image ? @"Fit Illustration" : @"Actual Size";
    if ([key isEqual:@"back"]) item.title = ([@[@"illustration", @"overlay", @"notebook", @"notebook-edit", @"passages", @"note-edit", @"find", @"shelf-edit", @"field-edit"] containsObject:self.context]) ? @"Close Panel" :
        ([self.context hasSuffix:@"-shelf"] ? @"Back to Library" : @"Back to Welcome");
    return [self enabled:key];
}

- (NSMenu *)menu:(NSString *)title {
    NSMenu *menu = [[NSMenu alloc] initWithTitle:title];
    NSMenuItem *root = [[NSMenuItem alloc] initWithTitle:title action:nil keyEquivalent:@""];
    [NSApp.mainMenu addItem:root];
    root.submenu = menu;
    return menu;
}

- (NSMenuItem *)add:(NSMenu *)menu title:(NSString *)title key:(NSString *)key action:(NSString *)action {
    NSMenuItem *item = [menu addItemWithTitle:title action:@selector(perform:) keyEquivalent:key];
    item.target = self;
    item.representedObject = action;
    return item;
}

- (NSMenu *)submenu:(NSMenu *)parent title:(NSString *)title {
    NSMenu *menu = [[NSMenu alloc] initWithTitle:title];
    menu.delegate = self;
    [parent addItemWithTitle:title action:nil keyEquivalent:@""].submenu = menu;
    return menu;
}

// NSDocumentController owns the system history, but this is a single-window
// reader. Route opens through Rust for save checks and passage restoration.
- (void)choosePath:(NSMenuItem *)item {
    [self emit:item.menu == self.recent ? @"path" : @"unwatch-folder" value:item.representedObject];
}

- (void)menuNeedsUpdate:(NSMenu *)menu {
    [menu removeAllItems];
    BOOL recent = menu == self.recent;
    NSMutableArray<NSString *> *paths = [NSMutableArray new];
    if (recent) {
        for (NSURL *url in NSDocumentController.sharedDocumentController.recentDocumentURLs) {
            if (url.isFileURL && [@[@"epub", @"txt"] containsObject:url.pathExtension.lowercaseString])
                [paths addObject:url.path];
        }
    } else if (self.folders.count) {
        [paths addObjectsFromArray:self.folders];
    }
    NSCountedSet *names = [NSCountedSet new];
    for (NSString *path in paths) [names addObject:path.lastPathComponent];
    for (NSString *path in paths) {
        NSString *name = path.lastPathComponent;
        if (!recent || [names countForObject:name] > 1) name = path.stringByAbbreviatingWithTildeInPath;
        NSMenuItem *item = [menu addItemWithTitle:name action:@selector(choosePath:) keyEquivalent:@""];
        item.target = self;
        item.representedObject = path;
        item.toolTip = path;
    }
    if (recent) {
        if (paths.count) [menu addItem:NSMenuItem.separatorItem];
        [self add:menu title:@"Clear Menu" key:@"" action:@"clear-recent"];
    } else if (!paths.count) {
        [menu addItemWithTitle:@"No Watched Folders" action:nil keyEquivalent:@""].enabled = NO;
    }
}

- (void)menus {
    NSApp.mainMenu = [NSMenu new];
    NSMenu *main = [self menu:@"Sinopia"];
    [main addItemWithTitle:@"About Sinopia" action:@selector(orderFrontStandardAboutPanel:) keyEquivalent:@""];
    [main addItem:NSMenuItem.separatorItem];
    [self add:main title:@"Settings…" key:@"," action:@"settings"];
    [main addItem:NSMenuItem.separatorItem];
    [main addItemWithTitle:@"Hide Sinopia" action:@selector(hide:) keyEquivalent:@"h"];
    [main addItemWithTitle:@"Hide Others" action:@selector(hideOtherApplications:) keyEquivalent:@"h"]
        .keyEquivalentModifierMask = NSEventModifierFlagCommand | NSEventModifierFlagOption;
    [main addItemWithTitle:@"Show All" action:@selector(unhideAllApplications:) keyEquivalent:@""];
    [main addItem:NSMenuItem.separatorItem];
    [self add:main title:@"Quit Sinopia" key:@"q" action:@"quit"];
    NSMenu *file = [self menu:@"File"];
    [self add:file title:@"Open Book…" key:@"o" action:@"open"];
    self.recent = [self submenu:file title:@"Open Recent"];
    [self add:file title:@"Open Library Folder…" key:@"O" action:@"folder"];
    [self add:file title:@"Add Book to Library…" key:@"a" action:@"add-book"].keyEquivalentModifierMask =
        NSEventModifierFlagCommand | NSEventModifierFlagOption;
    [file addItem:NSMenuItem.separatorItem];
    [self add:file title:@"Export Notebook…" key:@"E" action:@"export-notebook"];
    [self add:file title:@"Cancel Notebook Export" key:@"" action:@"cancel-notebook-export"];
    [self add:file title:@"Recover Notes…" key:@"" action:@"recover-notes"];
    [self add:file title:@"Back Up Reading Data…" key:@"" action:@"backup"];
    [self add:file title:@"Restore Reading Data…" key:@"" action:@"restore"];
    [file addItem:NSMenuItem.separatorItem];
    [self add:file title:@"Retry Saving Position" key:@"s" action:@"retry"];
    [self add:file title:@"Rescan Library" key:@"r" action:@"rescan"];
    if (self.network) {
        [file addItem:NSMenuItem.separatorItem];
        [self add:file title:@"OPDS Catalog…" key:@"K" action:@"opds"];
        [self add:file title:@"KOReader Sync…" key:@"k" action:@"sync"];
    }
    [file addItem:NSMenuItem.separatorItem];
    [file addItemWithTitle:@"Close Window" action:@selector(performClose:) keyEquivalent:@"w"];
    NSMenu *edit = [self menu:@"Edit"];
    [self add:edit title:@"Undo" key:@"z" action:@"undo"];
    [self add:edit title:@"Redo" key:@"Z" action:@"redo"];
    [edit addItem:NSMenuItem.separatorItem];
    [self add:edit title:@"Cut" key:@"x" action:@"cut"];
    [self add:edit title:@"Select Text" key:@"" action:@"selecttext"];
    [self add:edit title:@"Copy" key:@"c" action:@"copy"];
    [self add:edit title:@"Paste" key:@"v" action:@"paste"];
    [self add:edit title:@"Select All" key:@"a" action:@"selectquery"];
    [self add:edit title:@"Add or Edit Note…" key:@"n" action:@"annotate"];
    [self add:edit title:@"Highlight Selection" key:@"H" action:@"highlight"];
    [edit addItem:NSMenuItem.separatorItem];
    [self add:edit title:@"Find in Book" key:@"f" action:@"search"];
    [self add:edit title:@"Find Next" key:@"g" action:@"findnext"];
    [self add:edit title:@"Find Previous" key:@"G" action:@"findprevious"];
    NSMenu *view = [self menu:@"View"];
    for (NSString *theme in themes()) [self add:view title:theme key:@"" action:theme];
    [view addItem:NSMenuItem.separatorItem];
    [self add:view title:@"Show Toolbar" key:@"t" action:@"toolbar"].keyEquivalentModifierMask =
        NSEventModifierFlagCommand | NSEventModifierFlagOption;
    [self add:view title:@"Show Reading Progress" key:@"p" action:@"footer"].keyEquivalentModifierMask =
        NSEventModifierFlagCommand | NSEventModifierFlagOption;
    [view addItem:NSMenuItem.separatorItem];
    [self add:view title:@"Enter Full Screen" key:@"f" action:@"fullscreen"].keyEquivalentModifierMask =
        NSEventModifierFlagControl | NSEventModifierFlagCommand;
    NSMenu *shelf = [self menu:@"Library"];
    [self add:shelf title:@"View as Grid" key:@"1" action:@"grid"];
    [self add:shelf title:@"View as List" key:@"2" action:@"list"];
    [shelf addItem:NSMenuItem.separatorItem];
    [self add:shelf title:@"Notebook" key:@"n" action:@"notebook"];
    [self add:shelf title:@"Continue Reading" key:@"u" action:@"continue"];
    [self add:shelf title:@"Collections…" key:@"j" action:@"collections"];
    [self add:shelf title:@"Book Details…" key:@"I" action:@"details"];
    [self add:shelf title:@"Exchange with Reader…" key:@"e" action:@"devices"];
    [shelf addItem:NSMenuItem.separatorItem];
    [self add:shelf title:@"Watch Folder…" key:@"" action:@"watch-folder"];
    self.watched = [self submenu:shelf title:@"Stop Watching Folder"];
    self.recursive = [self add:shelf title:@"Include Subfolders" key:@"" action:@"recursive"];
    NSMenu *read = [self menu:@"Reading"];
    [self add:read title:@"Back to Library" key:@"[" action:@"back"];
    [self add:read title:@"Previous Location" key:@"[" action:@"goback"].keyEquivalentModifierMask =
        NSEventModifierFlagCommand | NSEventModifierFlagOption;
    [self add:read title:@"Next Location" key:@"]" action:@"goforward"].keyEquivalentModifierMask =
        NSEventModifierFlagCommand | NSEventModifierFlagOption;
    [read addItem:NSMenuItem.separatorItem];
    [self add:read title:@"Add Bookmark" key:@"b" action:@"bookmark"];
    [self add:read title:@"Bookmarks & Highlights" key:@"B" action:@"marks"];
    [self add:read title:@"Table of Contents" key:@"t" action:@"contents"];
    [self add:read title:@"Illustrations & Links" key:@"p" action:@"references"];
    [self add:read title:@"Go to Page or Percentage…" key:@"J" action:@"goto"];
    [self add:read title:@"Previous Page" key:@"" action:@"previous"];
    [self add:read title:@"Next Page" key:@"" action:@"next"];
    [read addItem:NSMenuItem.separatorItem];
    [self add:read title:@"Text & Layout…" key:@"" action:@"type"];
    [self add:read title:@"Advanced Typography…" key:@"l" action:@"advanced"];
    [self add:read title:@"Larger Text" key:@"+" action:@"larger"];
    [self add:read title:@"Smaller Text" key:@"-" action:@"smaller"];
    [self add:read title:@"Actual Size" key:@"0" action:@"reset"];
    [read addItem:NSMenuItem.separatorItem];
    [self add:read title:@"Dictionary" key:@"d" action:@"lookup"];
    [self add:read title:@"Reading Statistics" key:@"i" action:@"stats"];
    NSMenu *window = [self menu:@"Window"];
    [window addItemWithTitle:@"Minimize" action:@selector(performMiniaturize:) keyEquivalent:@"m"];
    [window addItemWithTitle:@"Zoom" action:@selector(performZoom:) keyEquivalent:@""];
    NSApp.windowsMenu = window;
}

- (NSArray *)toolbarDefaultItemIdentifiers:(NSToolbar *)toolbar {
    if ([toolbar.identifier isEqual:@"SinopiaLibrary"]) {
        NSMutableArray *items = [@[@"open", @"folder", NSToolbarFlexibleSpaceItemIdentifier,
                                   @"search", @"notebook", @"details", @"collections", @"stats"] mutableCopy];
        if (self.network) [items addObject:@"sync"];
        [items addObject:@"settings"];
        return items;
    }
    NSMutableArray *items = [@[@"back", @"open", @"folder", NSToolbarFlexibleSpaceItemIdentifier,
                               @"search", @"contents", @"references", @"bookmark", @"marks", @"type", @"lookup", @"stats"] mutableCopy];
    if (self.network) [items addObject:@"sync"];
    [items addObject:@"settings"];
    return items;
}

- (NSArray *)toolbarAllowedItemIdentifiers:(NSToolbar *)toolbar {
    return [self toolbarDefaultItemIdentifiers:toolbar];
}

- (NSToolbarItem *)toolbar:(NSToolbar *)toolbar itemForItemIdentifier:(NSString *)key
    willBeInsertedIntoToolbar:(BOOL)flag {
    NSDictionary *items = @{
        @"back": @[@"Back", @"chevron.left"], @"open": @[@"Open Book", @"book"],
        @"folder": @[@"Open Library Folder", @"folder"], @"contents": @[@"Contents", @"list.bullet"],
        @"type": @[@"Text & Layout", @"textformat.size"], @"lookup": @[@"Dictionary", @"character.book.closed"],
        @"stats": @[@"Reading Statistics", @"chart.bar"], @"sync": @[@"KOReader Sync", @"arrow.triangle.2.circlepath"],
        @"search": @[@"Find", @"magnifyingglass"], @"bookmark": @[@"Add Bookmark", @"bookmark"],
        @"marks": @[@"Bookmarks & Highlights", @"book.closed"],
        @"notebook": @[@"Notebook", @"note.text"],
        @"references": @[@"Illustrations & Links", @"photo.on.rectangle"],
        @"collections": @[@"Collections", @"rectangle.stack"],
        @"details": @[@"Book Details", @"info.circle"],
        @"settings": @[@"Settings", @"gearshape"]
    };
    NSArray *info = items[key];
    if (!info) return nil;
    NSToolbarItem *item = [[NSToolbarItem alloc] initWithItemIdentifier:key];
    item.label = item.toolTip = info[0];
    if (@available(macOS 11, *)) {
        item.image = [NSImage imageWithSystemSymbolName:info[1] accessibilityDescription:info[0]];
        if (!item.image) item.image = [NSImage imageWithSystemSymbolName:@"text.book.closed" accessibilityDescription:info[0]];
    }
    item.target = self;
    item.action = @selector(perform:);
    return item;
}

- (void)openFromWelcome:(NSButton *)button {
    if (button.tag == 2) {
        NSURL *sample = [NSBundle.mainBundle URLForResource:@"The Tide Clock" withExtension:@"epub"];
        if (sample) [self emit:@"path" value:sample.path];
    } else {
        [self openPanel:button.tag == 0 ? @"folder" : @"open"];
    }
}

- (void)buildWelcome {
    NSView *page = self.window.contentView;
    NSView *welcome = self.welcome = [NSView new];
    welcome.translatesAutoresizingMaskIntoConstraints = NO;
    welcome.wantsLayer = YES;
    [page addSubview:welcome];
    NSImageView *icon = [NSImageView imageViewWithImage:NSApp.applicationIconImage];
    icon.imageScaling = NSImageScaleProportionallyUpOrDown;
    NSTextField *title = [NSTextField labelWithString:@"Sinopia"];
    title.font = [NSFont systemFontOfSize:32 weight:NSFontWeightBold];
    NSTextField *hint = [NSTextField labelWithString:@"Drop a folder, EPUB or text file here."];
    hint.font = [NSFont systemFontOfSize:14];
    NSStackView *stack = [NSStackView stackViewWithViews:@[icon, title, hint]];
    stack.orientation = NSUserInterfaceLayoutOrientationVertical;
    stack.alignment = NSLayoutAttributeCenterX;
    stack.spacing = 10;
    stack.translatesAutoresizingMaskIntoConstraints = NO;
    [stack setCustomSpacing:26 afterView:hint];
    [welcome addSubview:stack];
    NSMutableArray *buttons = [NSMutableArray new];
    for (NSString *label in @[@"Open Library Folder…", @"Open Book…", @"Read The Tide Clock"]) {
        NSButton *button = [NSButton buttonWithTitle:label target:self action:@selector(openFromWelcome:)];
        button.tag = buttons.count;
        [buttons addObject:button];
        [stack addArrangedSubview:button];
        [button.widthAnchor constraintEqualToConstant:226].active = YES;
        if (@available(macOS 11, *)) button.controlSize = NSControlSizeLarge;
    }
    self.choices = buttons;
    [NSLayoutConstraint activateConstraints:@[
        [welcome.leadingAnchor constraintEqualToAnchor:page.leadingAnchor],
        [welcome.trailingAnchor constraintEqualToAnchor:page.trailingAnchor],
        [welcome.topAnchor constraintEqualToAnchor:page.topAnchor],
        [welcome.bottomAnchor constraintEqualToAnchor:page.bottomAnchor],
        [stack.centerXAnchor constraintEqualToAnchor:welcome.centerXAnchor],
        [stack.centerYAnchor constraintEqualToAnchor:welcome.centerYAnchor],
        [icon.widthAnchor constraintEqualToConstant:112],
        [icon.heightAnchor constraintEqualToConstant:112]
    ]];
    welcome.layer.backgroundColor = NSColor.windowBackgroundColor.CGColor;
    hint.textColor = NSColor.secondaryLabelColor;
}

- (void)useToolbar:(NSString *)identifier {
    if ([self.toolbar.identifier isEqual:identifier]) return;
    NSWindow *window = self.window;
    self.toolbar = [[NSToolbar alloc] initWithIdentifier:identifier];
    self.toolbar.delegate = self;
    self.toolbar.displayMode = NSToolbarDisplayModeLabelOnly;
    if (@available(macOS 11, *)) {
        window.toolbarStyle = NSWindowToolbarStyleUnifiedCompact;
        self.toolbar.displayMode = NSToolbarDisplayModeIconOnly;
    }
    window.toolbar = self.toolbar;
    self.options = nil;
}

- (void)attach:(NSWindow *)window {
    self.window = window;
    NSView *bar = self.footer = [NSView new];
    bar.wantsLayer = YES;
    self.detail = [NSTextField labelWithString:@""];
    self.percent = [NSTextField labelWithString:@""];
    self.percent.alignment = NSTextAlignmentRight;
    self.detail.lineBreakMode = NSLineBreakByTruncatingTail;
    self.detail.font = [NSFont systemFontOfSize:12];
    self.percent.font = [NSFont monospacedDigitSystemFontOfSize:12 weight:NSFontWeightMedium];
    self.progress = [NSProgressIndicator new];
    self.progress.indeterminate = NO;
    self.progress.controlSize = NSControlSizeSmall;
    self.progress.maxValue = 1000;
    self.progress.accessibilityLabel = @"Estimated book progress";
    self.progress.toolTip = @"Go to Page or Percentage…";
    for (NSView *view in @[self.progress, self.percent]) {
        [view addGestureRecognizer:[[NSClickGestureRecognizer alloc] initWithTarget:self action:@selector(jumpFromFooter:)]];
    }
    NSView *page = window.contentView;
    [page addSubview:bar];
    bar.translatesAutoresizingMaskIntoConstraints = NO;
    NSButton *copyButton = [NSButton buttonWithTitle:@"Copy" target:self action:@selector(copyPassage:)];
    NSButton *highlightButton = [NSButton buttonWithTitle:@"Highlight" target:self action:@selector(highlightPassage:)];
    NSButton *noteButton = [NSButton buttonWithTitle:@"Note" target:self action:@selector(annotatePassage:)];
    NSButton *lookupButton = [NSButton buttonWithTitle:@"Look Up" target:self action:@selector(lookupPassage:)];
    self.selectionActions = [NSStackView stackViewWithViews:@[copyButton, highlightButton, noteButton, lookupButton]];
    self.selectionActions.spacing = 3;
    for (NSButton *button in self.selectionActions.arrangedSubviews) {
        button.controlSize = NSControlSizeSmall;
        button.font = [NSFont systemFontOfSize:NSFont.smallSystemFontSize];
    }
    self.selectionActions.hidden = YES;
    for (NSView *child in @[self.detail, self.progress, self.percent, self.selectionActions]) {
        child.translatesAutoresizingMaskIntoConstraints = NO;
        [bar addSubview:child];
        [child.centerYAnchor constraintEqualToAnchor:bar.centerYAnchor].active = YES;
    }
    self.normalDetail = [self.detail.trailingAnchor constraintEqualToAnchor:self.progress.leadingAnchor constant:-14];
    self.selectedDetail = [self.detail.trailingAnchor constraintEqualToAnchor:self.selectionActions.leadingAnchor constant:-10];
    [NSLayoutConstraint activateConstraints:@[
        [bar.bottomAnchor constraintEqualToAnchor:page.bottomAnchor],
        [bar.leadingAnchor constraintEqualToAnchor:page.leadingAnchor],
        [bar.trailingAnchor constraintEqualToAnchor:page.trailingAnchor],
        [bar.heightAnchor constraintEqualToConstant:36],
        [self.detail.leadingAnchor constraintEqualToAnchor:bar.leadingAnchor constant:20],
        self.normalDetail,
        [self.selectionActions.trailingAnchor constraintEqualToAnchor:bar.trailingAnchor constant:-16],
        [self.progress.widthAnchor constraintEqualToAnchor:bar.widthAnchor multiplier:0.24],
        [self.progress.trailingAnchor constraintEqualToAnchor:self.percent.leadingAnchor constant:-10],
        [self.percent.widthAnchor constraintEqualToConstant:42],
        [self.percent.trailingAnchor constraintEqualToAnchor:bar.trailingAnchor constant:-20]
    ]];
}
@end

bool sinopia_install(Handler handler, bool network) {
    if (!NSThread.isMainThread || !NSApp) return false;
    app = [Sinopia new];
    app.network = network;
    app.send = handler;
    // AppKit installs its own standard Apple event handlers during startup.
    // Replace only open-documents after those handlers have been registered,
    // before the initial Finder request. winit keeps its application delegate.
    [NSNotificationCenter.defaultCenter addObserver:app selector:@selector(willLaunch:)
        name:NSApplicationWillFinishLaunchingNotification object:NSApp];
    [NSNotificationCenter.defaultCenter addObserver:app selector:@selector(didLaunch:)
        name:NSApplicationDidFinishLaunchingNotification object:NSApp];
    [app menus];
    return true;
}

bool sinopia_has_sample(void) {
    return [NSBundle.mainBundle URLForResource:@"The Tide Clock" withExtension:@"epub"] != nil;
}

void sinopia_note_recent(const char *path) {
    NSString *name = @(path);
    if (name.length) [NSDocumentController.sharedDocumentController
        noteNewRecentDocumentURL:[NSURL fileURLWithPath:name isDirectory:NO]];
}

void sinopia_library_sources(bool recursive, const char *const *paths, size_t count) {
    app.recursive.state = recursive ? NSControlStateValueOn : NSControlStateValueOff;
    NSMutableArray *folders = [NSMutableArray arrayWithCapacity:count];
    for (size_t i = 0; i < count; i++) [folders addObject:@(paths[i])];
    app.folders = folders;
}

void sinopia_export_notebook(void) {
    if (![NSThread isMainThread] || !app.window || app.window.attachedSheet) return;
    NSSavePanel *panel = [NSSavePanel savePanel];
    panel.title = @"Export Notebook";
    panel.nameFieldStringValue = @"Sinopia Notebook.md";
    panel.message = @"Save the displayed passages and personal notes as Markdown (.md).";
    panel.prompt = @"Export";
    [app emit:@"pause" value:@""];
    [panel beginSheetModalForWindow:app.window completionHandler:^(NSModalResponse response) {
        [app emit:@"resume" value:@""];
        if (response == NSModalResponseOK && panel.URL.path)
            [app emit:@"save-notebook" value:panel.URL.path];
    }];
}

bool sinopia_pending_epub(void) {
    if (![NSThread isMainThread] || !app.window || app.window.attachedSheet) return false;
    NSOpenPanel *panel = [NSOpenPanel openPanel];
    panel.canChooseDirectories = NO;
    panel.canChooseFiles = YES;
    panel.allowsMultipleSelection = NO;
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    panel.allowedFileTypes = @[@"epub"];
#pragma clang diagnostic pop
    panel.prompt = @"Check and Retry";
    panel.message = @"Choose the original EPUB. Sinopia will retry only if the file and both saved positions still match.";
    [app emit:@"pause" value:@""];
    [panel beginSheetModalForWindow:app.window completionHandler:^(NSModalResponse response) {
        [app emit:@"resume" value:@""];
        if (response == NSModalResponseOK && panel.URL.path)
            [app emit:@"pending-epub" value:panel.URL.path];
    }];
    return true;
}

bool sinopia_reader_folder(void) {
    if (![NSThread isMainThread] || !app.window || app.window.attachedSheet) return false;
    NSOpenPanel *panel = [NSOpenPanel openPanel];
    panel.canChooseDirectories = YES;
    panel.canChooseFiles = NO;
    panel.canCreateDirectories = NO;
    panel.allowsMultipleSelection = NO;
    panel.prompt = @"Review";
    panel.message = @"Choose the reader’s Sinopia state folder or an offline copy.";
    [app emit:@"pause" value:@""];
    [panel beginSheetModalForWindow:app.window completionHandler:^(NSModalResponse response) {
        [app emit:@"resume" value:@""];
        if (response == NSModalResponseOK && panel.URL.path)
            [app emit:@"reader-folder" value:panel.URL.path];
    }];
    return true;
}

bool sinopia_watch_folder(void) {
    if (![NSThread isMainThread] || !app.window || app.window.attachedSheet) return false;
    [app openPanel:@"watch-folder"];
    return true;
}

void sinopia_choose(uint32_t index) {
    if (index < app.choices.count && !app.welcome.hidden && !app.window.attachedSheet)
        [app openFromWelcome:app.choices[index]];
}

void sinopia_update(const char *context, const char *options, const char *detail,
                    int32_t progress, uint32_t paper, uint32_t ink) {
    if (!app.window) {
        NSWindow *window = NSApp.mainWindow ?: NSApp.keyWindow ?: NSApp.windows.firstObject;
        if (!window) return;
        [app attach:window];
    }
    app.context = @(context);
    updateDestination(app.context, @(detail));
    if ([app.context isEqual:@"shelf"] || [app.context isEqual:@"shelf-edit"] || [app.context hasPrefix:@"notebook"]) {
        [app useToolbar:@"SinopiaLibrary"];
    } else if (!app.toolbar || ![app.context isEqual:@"overlay"]) {
        [app useToolbar:@"SinopiaReading"];
    }
    BOOL welcome = [app.context hasPrefix:@"welcome-"];
    if (welcome && !app.welcome) [app buildWelcome];
    app.welcome.hidden = !welcome;
    if (welcome) {
        NSInteger focus = [app.context.lastPathComponent componentsSeparatedByString:@"-"].lastObject.integerValue;
        for (NSButton *choice in app.choices) {
            choice.keyEquivalent = choice.tag == focus ? @"\r" : @"";
        }
        app.welcome.layer.backgroundColor = NSColor.windowBackgroundColor.CGColor;
    }
    NSArray *values = [@(options) componentsSeparatedByString:@" "];
    if (values.count != 11 && values.count != 12) return;
    if (![app.options[9] isEqual:values[9]]) {
        NSString *status = [values[9] stringByReplacingOccurrencesOfString:@"_" withString:@" "];
        if (@available(macOS 11, *)) app.window.subtitle = status;
        for (NSToolbarItem *item in app.toolbar.items) {
            if (![item.itemIdentifier isEqual:@"sync"]) continue;
            item.toolTip = status.length ? [@"KOReader Sync — " stringByAppendingString:status] : @"KOReader Sync";
            if (@available(macOS 11, *)) {
                item.image = [NSImage imageWithSystemSymbolName:@"arrow.triangle.2.circlepath"
                                      accessibilityDescription:item.toolTip];
            }
        }
    }
    if (![app.options[5] isEqual:values[5]]) {
        BOOL marked = [values[5] boolValue];
        for (NSToolbarItem *item in app.toolbar.items) {
            if (![item.itemIdentifier isEqual:@"bookmark"]) continue;
            item.label = item.toolTip = marked ? @"Remove Bookmark" : @"Add Bookmark";
            if (@available(macOS 11, *)) {
                item.image = [NSImage imageWithSystemSymbolName:(marked ? @"bookmark.fill" : @"bookmark")
                                        accessibilityDescription:item.label];
            }
        }
    }
    app.options = values;
    BOOL visible = [app.options[2] boolValue];
    if (app.toolbar.visible != visible) app.toolbar.visible = visible;
    [app.toolbar validateVisibleItems];
    app.footer.hidden = progress < 0;
    if (progress < 0) return;
    BOOL selected = [values[4] boolValue];
    if (app.selectedDetail.active != selected) {
        (selected ? app.normalDetail : app.selectedDetail).active = NO;
        (selected ? app.selectedDetail : app.normalDetail).active = YES;
    }
    app.selectionActions.hidden = !selected;
    app.percent.hidden = selected;
    app.progress.hidden = selected || progress > 1000;
    app.detail.stringValue = @(detail);
    app.detail.toolTip = app.detail.stringValue;
    app.progress.doubleValue = progress > 1000 ? 0 : progress;
    app.percent.stringValue = progress > 1000 ? @"—" : [NSString stringWithFormat:@"%d%%", progress / 10];
    app.percent.toolTip = @"Go to Page or Percentage…";
    app.footer.layer.backgroundColor = rgb(paper).CGColor;
    app.detail.textColor = [rgb(ink) colorWithAlphaComponent:0.75];
    app.percent.textColor = rgb(ink);
}

void sinopia_alert(const char *message, bool informational) {
    NSAlert *alert = [NSAlert new];
    if (informational) alert.alertStyle = NSAlertStyleInformational;
    alert.messageText = @(message);
    [app emit:@"pause" value:@""];
    [alert beginSheetModalForWindow:app.window completionHandler:^(NSModalResponse __unused result) {
        [app emit:@"resume" value:@""];
    }];
}
