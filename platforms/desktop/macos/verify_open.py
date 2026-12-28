"""Exercise macOS cold document delivery in a disposable native test bundle."""

from pathlib import Path
import plistlib
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent

# Keep the application delegate occupied, as it is in winit. The system
# installs standard handlers during launch, so testing a direct call to
# openDocuments: instead would miss the startup ordering regression.
MAIN = r"""
#import <AppKit/AppKit.h>
#include <unistd.h>

static _Noreturn void fail(int line) {
    [[NSString stringWithFormat:@"Native assertion failed at line %d", line] writeToFile:@(getenv("RESULT"))
        atomically:YES encoding:NSUTF8StringEncoding error:nil];
    exit(1);
}
#define abort() fail(__LINE__)

extern bool sinopia_install(void (*callback)(const char *, const char *), bool network);
extern void sinopia_update(const char *, const char *, const char *, int32_t, uint32_t, uint32_t);
extern void sinopia_resource_list(bool, const char *const *, const char *const *, size_t, size_t);

extern bool sinopia_review(const char *const *, uint32_t, NSUInteger);
extern void sinopia_close_review(void);
extern void sinopia_settings_ready(bool, const char *);
extern void sinopia_note_recent(const char *);
extern void sinopia_library_sources(bool, const char *const *, size_t);

// Exercise AppKit's document-controller interface without writing to the
// user's system Recent Items. Only the test application installs this class.
@interface TestHistory : NSDocumentController
@property (copy) NSArray<NSURL *> *urls;
@end
@implementation TestHistory
- (void)noteNewRecentDocumentURL:(NSURL *)url { self.urls = [@[url] arrayByAddingObjectsFromArray:self.urls ?: @[]]; }
- (NSArray<NSURL *> *)recentDocumentURLs { return self.urls; }
- (void)clearRecentDocuments:(id)sender { self.urls = @[]; }
@end

static BOOL checking;
static NSString *lastAction, *lastValue;

static void choose(NSMenuItem *item, NSString *action, NSString *value) {
    lastAction = lastValue = nil;
    if (![item.target validateMenuItem:item]) abort();
    [NSApp sendAction:item.action to:item.target from:item];
    if (![lastAction isEqual:action] || ![lastValue isEqual:value]) abort();
}

static NSMenu *submenu(NSString *section, NSString *title) {
    NSMenu *menu = [[NSApp.mainMenu itemWithTitle:section].submenu itemWithTitle:title].submenu;
    if (!menu.delegate) abort();
    [menu.delegate menuNeedsUpdate:menu];
    [menu update];
    return menu;
}

// Validate the installed menu against the same contexts Rust sends, without
// opening a real book, changing the clipboard or sending keyboard events.
static NSMenuItem *control(NSString *action, BOOL enabled) {
    for (NSMenuItem *menu in NSApp.mainMenu.itemArray) {
        for (NSMenuItem *item in menu.submenu.itemArray) {
            if (![item.representedObject isEqual:action]) continue;
            if ([item.target validateMenuItem:item] != enabled) abort();
            return item;
        }
    }
    abort();
}

static void checkReaderControls(void) {
    NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 640, 720)
        styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
    const char *idle = "Paper Medium true true false false false false false  false";
    const char *selected = "Paper Medium true true true true true false true Will_sync_on_close false";
    sinopia_update("book-epub", idle, "Page 1", 0, 0xffffff, 0);
    choose(control(@"goto", YES), @"goto", @"");
    control(@"add-book", YES);
    control(@"recover-notes", NO);
    control(@"backup", NO);
    control(@"restore", NO);
    choose(control(@"references", YES), @"references", @"");
    choose(control(@"annotate", YES), @"annotate", @"");
    control(@"export-notebook", NO);
    sinopia_update("shelf", idle, "", -1, 0xffffff, 0);
    control(@"goto", NO);
    choose(control(@"notebook", YES), @"notebook", @"");
    control(@"annotate", NO);
    sinopia_update("notebook-edit", idle, "", -1, 0xffffff, 0);
    control(@"paste", YES);
    control(@"search", YES);
    choose(control(@"export-notebook", YES), @"export-notebook", @"");
    control(@"cancel-notebook-export", NO);
    sinopia_update("notebook-export", idle, "", -1, 0xffffff, 0);
    control(@"export-notebook", NO);
    control(@"search", NO);
    choose(control(@"cancel-notebook-export", YES), @"cancel-notebook-export", @"");
    sinopia_update("passages", idle, "", -1, 0xffffff, 0);
    control(@"export-notebook", YES);
    control(@"annotate", YES);
    sinopia_update("illustration", idle, "", -1, 0xffffff, 0);
    control(@"references", NO);
    control(@"contents", NO);
    control(@"back", YES);
    control(@"larger", YES);
    control(@"smaller", YES);
    if (![control(@"reset", YES).title isEqual:@"Fit Illustration"]) abort();
    sinopia_update("book-epub", idle, "Page 1", 0, 0xffffff, 0);
    if (![control(@"reset", YES).title isEqual:@"Actual Size"]) abort();
    control(@"watch-folder", NO);
    control(@"recursive", NO);
    NSMenu *recent = submenu(@"File", @"Open Recent");
    if (recent.numberOfItems != 1 || recent.itemArray.lastObject.enabled) abort();
    sinopia_note_recent("/one/Notes.txt");
    sinopia_note_recent("/two/Notes.txt");
    sinopia_note_recent("/three/The Tide Clock — Test.epub");
    [recent.delegate menuNeedsUpdate:recent];
    [recent update];
    if (recent.numberOfItems != 5 ||
        [recent.itemArray[1].title isEqual:recent.itemArray[2].title]) abort();
    choose(recent.itemArray[0], @"path", @"/three/The Tide Clock — Test.epub");
    choose(recent.itemArray[1], @"path", @"/two/Notes.txt");
    [recent performActionForItemAtIndex:4];
    [recent.delegate menuNeedsUpdate:recent];
    [recent update];
    if (recent.numberOfItems != 1 || recent.itemArray.lastObject.enabled) abort();
    sinopia_update("book-text-shelf", idle, "Page 1", 0, 0xffffff, 0);
    control(@"references", NO);
    choose(control(@"add-book", YES), @"add-book", @"");
    const char *adding = "Paper Medium true true false false false false false  false true";
    sinopia_update("book-epub", adding, "Adding book", 0, 0xffffff, 0);
    if (![control(@"add-book", YES).title isEqual:@"Cancel Adding Book"]) abort();
    choose(control(@"add-book", YES), @"cancel-add-book", @"");
    sinopia_update("shelf", adding, "", -1, 0xffffff, 0);
    choose(control(@"add-book", YES), @"cancel-add-book", @"");
    sinopia_update("book-epub", idle, "Page 1", 0, 0xffffff, 0);
    if (![control(@"add-book", YES).title isEqual:@"Add Book to Library…"]) abort();
    if (!window.toolbar || ![control(@"search", YES).keyEquivalent isEqual:@"f"]) abort();
    control(@"grid", NO);
    control(@"details", NO);
    control(@"copy", NO);
    control(@"bookmark", YES);
    control(@"retry", NO);
    sinopia_update("book-epub", "Paper Medium true true false false false false false  true",
                   "Position unsaved", 65535, 0xffffff, 0);
    if (![control(@"retry", YES).keyEquivalent isEqual:@"s"]) abort();
    control(@"goback", NO);
    control(@"advanced", YES);
    sinopia_update("book-epub", selected, "Text selected", 500, 0xffffff, 0);
    if (![control(@"lookup", YES).title isEqual:@"Look Up Selection"]) abort();
    if (![control(@"bookmark", YES).title isEqual:@"Remove Bookmark"]) abort();
    if (@available(macOS 11, *)) {
        if (![window.subtitle isEqual:@"Will sync on close"]) abort();
    }
    control(@"copy", YES);
    control(@"highlight", YES);
    control(@"goback", YES);
    control(@"goforward", NO);
    sinopia_update("find", selected, "", -1, 0xffffff, 0);
    control(@"copy", NO);
    control(@"paste", YES);
    control(@"findprevious", YES);
    control(@"findnext", YES);
    control(@"back", YES);
    sinopia_update("shelf", idle, "", -1, 0xffffff, 0);
    control(@"add-book", NO);
    control(@"watch-folder", YES);
    const char *folders[] = {"/books/History", "/books/文学"};
    sinopia_library_sources(true, folders, 2);
    if (control(@"recursive", YES).state != NSControlStateValueOn) abort();
    choose(control(@"recursive", YES), @"recursive", @"");
    NSMenu *watched = submenu(@"Library", @"Stop Watching Folder");
    if (watched.numberOfItems != 2) abort();
    choose(watched.itemArray[1], @"unwatch-folder", @"/books/文学");
    sinopia_library_sources(false, NULL, 0);
    [watched.delegate menuNeedsUpdate:watched];
    [watched update];
    if (control(@"recursive", YES).state != NSControlStateValueOff ||
        watched.numberOfItems != 1 || watched.itemArray.firstObject.enabled) abort();
    if (![control(@"search", YES).title isEqual:@"Search Library"]) abort();
    if (@available(macOS 11, *)) {
        if (window.subtitle.length) abort();
    }
    control(@"retry", NO);
    control(@"grid", YES);
    control(@"list", YES);
    control(@"collections", YES);
    control(@"devices", YES);
    choose(control(@"recover-notes", YES), @"recover-notes", @"");
    control(@"backup", YES);
    control(@"restore", YES);
    control(@"continue", YES);
    control(@"details", YES);
    if (![window.toolbar.identifier isEqual:@"SinopiaLibrary"]) abort();
    control(@"marks", NO);
    control(@"paste", NO);
    sinopia_update("shelf-edit", idle, "", -1, 0xffffff, 0);
    control(@"paste", YES);
    control(@"devices", NO);
    control(@"back", YES);
    sinopia_update("field-edit", idle, "", -1, 0xffffff, 0);
    if (![control(@"paste", YES).keyEquivalent isEqual:@"v"]) abort();
    if (![control(@"back", YES).title isEqual:@"Close Panel"]) abort();
    sinopia_update("overlay", idle, "", -1, 0xffffff, 0);
    control(@"paste", NO);
    sinopia_update("book-epub", idle, "", -1, 0xffffff, 0);
    if (![window.toolbar.identifier isEqual:@"SinopiaReading"]) abort();
    choose(control(@"settings", YES), @"settings-open", @"");
    NSWindow *sheet = window.attachedSheet;
    if (!sheet) abort();
    const char *names[] = {"Sample", "Second"};
    const char *tokens[] = {"first-id", "second-id"};
    sinopia_resource_list(false, names, tokens, 2, 1);
    sinopia_resource_list(true, names, tokens, 1, 1);
    sinopia_settings_ready(false, "Ready");
    NSPopUpButton *fonts = nil;
    NSButton *reopen = nil, *font = nil, *dictionary = nil, *done = nil;
    NSButton *remove = nil, *replace = nil;
    for (NSView *view in sheet.contentView.subviews) {
        if ([view isKindOfClass:NSPopUpButton.class]) {
            if (!view.tag) fonts = (NSPopUpButton *)view;
        } else if ([view isKindOfClass:NSButton.class]) {
            NSButton *button = (NSButton *)view;
            if (button.tag == 4) reopen = button;
            if (!button.tag && [button.title isEqual:@"Remove…"]) remove = button;
            if (button.tag == 1 && [button.title isEqual:@"Replace…"]) replace = button;
            if ([button.title isEqual:@"Done"]) done = button;
            if ([button.title isEqual:@"Disable"]) {
                if (button.tag) dictionary = button;
                else font = button;
            }
        }
    }
    if (!remove || !replace || !reopen || !font || !dictionary || !done || fonts.numberOfItems != 2) abort();
    [reopen performClick:nil];
    if (![lastAction isEqual:@"reopen"] || ![lastValue isEqual:@"on"] || done.enabled) abort();
    sinopia_settings_ready(true, "Saved");
    [fonts selectItemAtIndex:1];
    [NSApp sendAction:fonts.action to:fonts.target from:fonts];
    if (![font.title isEqual:@"Enable"]) abort();
    if (!remove.enabled || !replace.enabled ||
        ![remove.accessibilityLabel isEqual:@"Remove font Second"] ||
        ![replace.accessibilityLabel isEqual:@"Replace dictionary Sample"]) abort();
    [remove performClick:nil];
    if (!sheet.attachedSheet) abort();
    [sheet endSheet:sheet.attachedSheet returnCode:NSAlertFirstButtonReturn];
    for (int i=0; i<50 && sheet.attachedSheet; ++i)
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:.02]];
    if (sheet.attachedSheet || ![lastAction isEqual:@"reopen"] || !done.enabled) abort();
    [remove performClick:nil];
    if (!sheet.attachedSheet) abort();
    [sheet endSheet:sheet.attachedSheet returnCode:NSAlertSecondButtonReturn];
    for (int i=0; i<50 && ![lastAction isEqual:@"remove-font"]; ++i)
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:.02]];
    if (![lastAction isEqual:@"remove-font"] || ![lastValue isEqual:@"Second\nsecond-id"] ||
        remove.enabled || replace.enabled || done.enabled) abort();
    sinopia_settings_ready(true, "Updated");
    [font performClick:nil];
    if (![lastAction isEqual:@"enable-font"] || ![lastValue isEqual:@"Second"]) abort();
    sinopia_resource_list(false, names, tokens, 2, 2);
    sinopia_settings_ready(true, "Updated");
    if (![font.title isEqual:@"Disable"] || fonts.indexOfSelectedItem != 1) abort();
    [dictionary performClick:nil];
    if (![lastAction isEqual:@"disable-dictionary"] || ![lastValue isEqual:@"Sample"]) abort();
    sinopia_settings_ready(true, "Updated");

    [done performClick:nil];
    for (int i=0; i<50 && window.attachedSheet; ++i)
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:.02]];
    if (window.attachedSheet) abort();
    sinopia_update("welcome-0", idle, "", -1, 0xffffff, 0);
    control(@"backup", YES);
    control(@"restore", YES);
    const char *busy[] = {"Checking notebooks…","", "", "", "", "Cancel", "", "", "", ""};
    if (!sinopia_review(busy,0,0)) abort();
    NSWindow *review = window.attachedSheet;
    if (!review || ![lastAction isEqual:@"pause"]) abort();
    control(@"restore", NO);
    const char *page[] = {"Tide","Three passages","My notes","New notes","Mark", "Cancel","Skip Book","Previous","Next","Review…"};
    if (!sinopia_review(page,15,1) || window.attachedSheet != review) abort();
    NSSegmentedControl *segments=nil;
    for (NSView *v in review.contentView.subviews) {
        if ([v isKindOfClass:NSSegmentedControl.class]) segments=(NSSegmentedControl *)v;
    }
    if (!segments || segments.hidden || !segments.enabled || segments.selectedSegment != 1) abort();
    segments.selectedSegment = 3;
    [segments sendAction:segments.action to:segments.target];
    if (![lastAction isEqual:@"review-action"] || ![lastValue isEqual:@"8"]) abort();
    if (!sinopia_review(page,15,3) || !segments.enabled) abort();
    sinopia_close_review();
    for (int i=0; i<50 && ![lastAction isEqual:@"resume"]; ++i)
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:.02]];
    if (window.attachedSheet || ![lastAction isEqual:@"resume"]) abort();

    sinopia_update("jump", idle, "Enter a page or percentage", -1, 0xffffff, 0);
    NSWindow *jump = window.attachedSheet;
    NSSegmentedControl *unit = nil;
    NSTextField *input = nil;
    NSButton *go = nil;
    for (NSView *v in jump.contentView.subviews) {
        if ([v isKindOfClass:NSSegmentedControl.class]) unit = (NSSegmentedControl *)v;
        if ([v isKindOfClass:NSTextField.class] && [(NSTextField *)v isEditable]) input = (NSTextField *)v;
        if ([v isKindOfClass:NSButton.class] && [[(NSButton *)v title] isEqual:@"Go"]) go = (NSButton *)v;
    }
    if (!unit || !input || !go || unit.selectedSegment != 0) abort();
    input.stringValue = @"12";
    [go performClick:nil];
    if (![lastAction isEqual:@"jump-submit"] || ![lastValue isEqual:@"12"] || go.enabled) abort();
    sinopia_update("jump-busy", idle, "Finding location…", -1, 0xffffff, 0);
    if (input.enabled || unit.enabled || go.enabled) abort();
    sinopia_update("jump", idle, "Page outside this book", -1, 0xffffff, 0);
    if (!input.enabled || !unit.enabled || !go.enabled || jump != window.attachedSheet) abort();
    unit.selectedSegment = 1;
    input.stringValue = @"72";
    [go performClick:nil];
    if (![lastAction isEqual:@"jump-submit"] || ![lastValue isEqual:@"72%"]) abort();
    [jump cancelOperation:nil];
    if (![lastAction isEqual:@"jump-cancel"]) abort();
    sinopia_update("book-epub", idle, "Page 1", 0, 0xffffff, 0);
    for (int i=0; i<50 && window.attachedSheet; ++i)
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:.02]];
    if (window.attachedSheet) abort();

    sinopia_update("jump-epub", idle, "Go to", -1, 0xffffff, 0);
    jump = window.attachedSheet;
    for (NSView *v in jump.contentView.subviews) {
        if ([v isKindOfClass:NSSegmentedControl.class]) unit = (NSSegmentedControl *)v;
        if ([v isKindOfClass:NSTextField.class] && [(NSTextField *)v isEditable]) input = (NSTextField *)v;
        if ([v isKindOfClass:NSButton.class] && [[(NSButton *)v title] isEqual:@"Go"]) go = (NSButton *)v;
    }
    if (unit.segmentCount != 3 || unit.selectedSegment != 2) abort();
    for (NSString *entry in @[@"12", @"5:3", @"72%"]) {
        input.stringValue = entry;
        [go performClick:nil];
        NSString *target = [entry isEqual:@"12"] ? @"c12" : entry;
        if (![lastAction isEqual:@"jump-submit"] || ![lastValue isEqual:target]) abort();
        sinopia_update("jump-epub", idle, "Try again", -1, 0xffffff, 0);
    }
    unit.selectedSegment = 0;
    input.stringValue = @"12";
    [go performClick:nil];
    if (![lastValue isEqual:@"12"]) abort();
    sinopia_update("book-epub", idle, "Chapter page 1", 0, 0xffffff, 0);
    for (int i=0; i<50 && window.attachedSheet; ++i)
        [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:.02]];
    if (window.attachedSheet) abort();
}

@interface TestDelegate : NSObject <NSApplicationDelegate>
@end
@implementation TestDelegate
@end

static void receive(const char *action, const char *value) {
    if (checking) {
        lastAction = @(action);
        lastValue = @(value);
        return;
    }
    static NSString *document;
    if (strcmp(action, "path") == 0) {
        if (NSDocumentController.sharedDocumentController.recentDocumentURLs.count) abort();
        document = @(value);
    }
    if (strcmp(action, "launch-ready") == 0) {
        if (!document && !getenv("EMPTY_LAUNCH")) abort();
        checking = YES;
        checkReaderControls();
        [(document ?: @"ready") writeToFile:@(getenv("RESULT")) atomically:YES
                     encoding:NSUTF8StringEncoding error:nil];
        exit(0);
    }
}

int main(void) {
    @autoreleasepool {
        alarm(10);
        [NSApplication sharedApplication];
        TestHistory *history = [TestHistory new];
        if (NSDocumentController.sharedDocumentController != history) abort();
        TestDelegate *delegate = [TestDelegate new];
        NSApp.delegate = delegate;
        if (!sinopia_install(receive, false) || NSApp.delegate != delegate) return 1;
        [NSApp run];
        return 1;
    }
}
"""


def main():
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp).resolve()
        bundle = work / "Sinopia Launch Check.app"
        binary = bundle / "Contents/MacOS/check"
        binary.parent.mkdir(parents=True)
        info = plistlib.loads((HERE / "Info.plist").read_bytes())
        info.update(CFBundleIdentifier="io.github.jfmyers9.sinopia.launchcheck",
                    CFBundleExecutable="check", LSUIElement=True)
        (bundle / "Contents/Info.plist").write_bytes(plistlib.dumps(info))
        source = work / "main.m"
        source.write_text(MAIN)
        subprocess.run(["xcrun", "clang", "-fobjc-arc", "-framework", "AppKit",
                        "-framework", "QuartzCore", HERE.parent / "appkit/src/AppKit.m",
                        source, "-o", binary], check=True)
        subprocess.run(["codesign", "--force", "--sign", "-", bundle], check=True)
        for suffix in ("epub", "txt"):
            path = work / f"The Tide Clock — Test.{suffix}"
            path.write_bytes((HERE.parents[2] / "examples" / f"the-tide-clock.{suffix}").read_bytes())
            result = work / f"{suffix}.result"
            subprocess.run(["open", "-n", "-g", "-W", "-a", bundle, "--env",
                            f"RESULT={result}", path], check=True, timeout=20)
            if not result.exists() or result.read_text() != str(path):
                detail = result.read_text() if result.exists() else "No callback"
                raise RuntimeError(f"macOS failed to deliver the {suffix} path to the reader. {detail}")
            print(f"Received {suffix} on cold launch")
        result = work / "empty.result"
        subprocess.run(["open", "-n", "-g", "-W", "-a", bundle, "--env", f"RESULT={result}",
                        "--env", "EMPTY_LAUNCH=1"], check=True, timeout=20)
        if not result.exists() or result.read_text() != "ready":
            raise RuntimeError("Expected launch-ready without a document.")
        print("Settings, recovery sheet and launch without a document passed")


if __name__ == "__main__":
    main()
