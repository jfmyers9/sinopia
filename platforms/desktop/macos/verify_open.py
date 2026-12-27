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

extern bool sinopia_install(void (*callback)(const char *, const char *), bool network);
extern void sinopia_update(const char *, const char *, const char *, int32_t, uint32_t, uint32_t);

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
    if (![control(@"search", YES).title isEqual:@"Search Library"]) abort();
    if (@available(macOS 11, *)) {
        if (window.subtitle.length) abort();
    }
    control(@"retry", NO);
    control(@"grid", YES);
    control(@"list", YES);
    control(@"collections", YES);
    control(@"devices", YES);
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
}

@interface TestDelegate : NSObject <NSApplicationDelegate>
@end
@implementation TestDelegate
@end

static void receive(const char *action, const char *value) {
    if (strcmp(action, "path") == 0) {
        [@(value) writeToFile:@(getenv("RESULT")) atomically:YES
                     encoding:NSUTF8StringEncoding error:nil];
        exit(0);
    }
}

int main(void) {
    @autoreleasepool {
        alarm(10);
        [NSApplication sharedApplication];
        TestDelegate *delegate = [TestDelegate new];
        NSApp.delegate = delegate;
        if (!sinopia_install(receive, false) || NSApp.delegate != delegate) return 1;
        checkReaderControls();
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
                raise RuntimeError(f"macOS failed to deliver the {suffix} path to the reader")
            print(f"Received {suffix} on cold launch")


if __name__ == "__main__":
    main()
