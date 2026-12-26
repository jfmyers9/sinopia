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
