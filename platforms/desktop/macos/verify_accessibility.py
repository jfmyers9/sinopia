"""Exercise the actual AppKit accessibility providers in a private, offscreen window.

No assistive client, Accessibility permission or system settings changes needed.
"""

from pathlib import Path
import subprocess
import tempfile

SOURCE = Path(__file__).resolve().parents[1] / "appkit" / "src"

MAIN = r"""
#import "AppKit.m"

#define CHECK(test) do { if (!(test)) { \
    fprintf(stderr, "Failed at %d: %s\n", __LINE__, #test); return 1; } } while (0)
#define ITEM(text, ...) { (const uint8_t *)(text), sizeof(text) - 1, { __VA_ARGS__ } }

static NSString *action, *value;
static void receive(const char *name, const char *argument) {
    action = @(name);
    value = @(argument);
}

// Simulate a sheet without showing UI or making the test window key.
@interface Probe : NSWindow
@property BOOL modal, key;
@end
@implementation Probe
- (BOOL)isKeyWindow { return self.key; }
- (NSWindow *)attachedSheet { return self.modal ? self : nil; }
@end

@interface Canvas : NSView
@property int down, up, drag, move, wheel, right;
@end
@implementation Canvas
- (BOOL)acceptsFirstResponder { return YES; }
- (void)mouseDown:(NSEvent *)event { self.down++; }
- (void)mouseDragged:(NSEvent *)event { self.drag++; }
- (void)mouseUp:(NSEvent *)event { self.up++; }
- (void)mouseMoved:(NSEvent *)event { self.move++; }
- (void)scrollWheel:(NSEvent *)event { self.wheel++; }
- (void)rightMouseDown:(NSEvent *)event { self.right++; }
@end

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
        Probe *window = [[Probe alloc] initWithContentRect:NSMakeRect(100, 100, 640, 720)
            styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
        CHECK(sinopia_install(receive, false));
        window.contentView = [[Canvas alloc] initWithFrame:window.contentView.bounds];
        [app attach:window];
        const char *options = "Paper Medium true true false false false false false  false";
        sinopia_update("shelf", options, "", -1, 0xffffff, 0);
        CHECK([app enabled:@"recover-notes"] && [app enabled:@"backup"] && [app enabled:@"restore"]);
        sinopia_request_recovery();
        CHECK([action isEqual:@"recover-notes"]);
        SinopiaReview *review = [[SinopiaReview alloc] initWithContentRect:NSMakeRect(0,0,680,450)
            styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
        [review build];
        const char *fields[] = {"A book", "Passage 1", "Saved note", "Changed note", "No mark",
            "Cancel", "Skip Book", "Previous", "Next", "Review…"};
        [review displayFields:fields options:11 selected:1];
        CHECK(review.choices.selectedSegment == 1 && ![review.choices isEnabledForSegment:2]);
        CHECK(!review.columns[1].hidden && ![(NSTextView *)review.columns[1].documentView isEditable]);
        CHECK([[(NSTextView *)review.columns[1].documentView string] isEqual:@"Changed note"]);
        CHECK(NSMaxX(review.actions[0].frame) < NSMinX(review.actions[1].frame));
        review.choices.selectedSegment = 0;
        [review press:review.choices];
        CHECK([action isEqual:@"review-action"] && [value isEqual:@"5"]);
        CHECK(!review.actions[4].enabled);
        [review displayFields:fields options:0 selected:0];
        CHECK(review.choices.hidden && review.columns[1].hidden && review.actions[4].enabled);
        [review cancelOperation:nil];
        CHECK([value isEqual:@"0"]);
        sinopia_update("book-epub", "Paper Medium true true true true true false true  false",
                       "Text selected", 500, 0xffffff, 0);
        NSButton *lookup = (NSButton *)app.selectionActions.arrangedSubviews.lastObject;
        CHECK(!app.selectionActions.hidden && [lookup.title isEqual:@"Look Up"]);
        [lookup sendAction:lookup.action to:lookup.target];
        CHECK([action isEqual:@"lookup"]);
        [app jumpFromFooter:nil];
        CHECK([action isEqual:@"goto"]);
        sinopia_update("shelf", "Paper Medium true true false false false false false  false",
                       "", -1, 0xffffff, 0);
        SinopiaAXItem books[] = {
            ITEM("First book", .1, .15, .8, .1), ITEM("Second — author", .1, .25, .8, .1)
        };
        CHECK([window makeFirstResponder:window.contentView]);
        NSResponder *responder = window.firstResponder;
        window.key = YES;
        sinopia_accessibility(1, "Library", books, 2, 0);
        SinopiaAXPage *page = sinopiaPage;
        CHECK(page && [window.contentView.accessibilityChildren containsObject:page]);
        CHECK([page.accessibilityRole isEqual:NSAccessibilityGroupRole]);
        CHECK([page.accessibilityLabel isEqual:@"Library"]);
        CHECK(page.accessibilityChildrenInNavigationOrder.count == 2);
        SinopiaAXBook *first = page.accessibilityChildren.firstObject;
        SinopiaAXBook *second = page.accessibilityChildren.lastObject;
        CHECK(first.isAccessibilityFocused && !second.isAccessibilityFocused);
        CHECK(first.isAccessibilitySelected && !second.isAccessibilitySelected);
        CHECK([second.accessibilityRole isEqual:NSAccessibilityButtonRole]);
        CHECK([second.accessibilityLabel isEqual:@"Second — author"]);
        CHECK(second.accessibilityParent == page && second.accessibilityWindow == window);
        NSRect r = second.accessibilityFrame;
        CHECK(NSWidth(r) > 0 && NSMaxY(r) <= NSMinY(first.accessibilityFrame) + .01);
        CHECK([page accessibilityHitTest:NSMakePoint(NSMidX(r), NSMidY(r))] == second);
        CHECK([window accessibilityHitTest:NSMakePoint(NSMidX(r), NSMidY(r))] == second);
        Canvas *canvas = (Canvas *)window.contentView;
        NSEvent *event = [NSEvent mouseEventWithType:NSEventTypeLeftMouseDown
            location:NSMakePoint(105, 110) modifierFlags:0 timestamp:0 windowNumber:window.windowNumber
            context:nil eventNumber:1 clickCount:1 pressure:0];
        [page mouseDown:event];
        [page mouseDragged:event];
        [page mouseUp:event];
        [page mouseMoved:event];
        [page scrollWheel:event];
        [page rightMouseDown:event];
        CHECK(canvas.down == 1 && canvas.drag == 1 && canvas.up == 1);
        CHECK(canvas.move == 1 && canvas.wheel == 1 && canvas.right == 1);
        CHECK(window.firstResponder == responder);
        sinopia_accessibility(1, "Library", books, 2, 1);
        CHECK(page.accessibilitySelectedChildren.firstObject == second);
        CHECK(page.accessibilityFocusedUIElement == second && second.isAccessibilitySelected);
        CHECK(second.isAccessibilityEnabled);
        CHECK([second isAccessibilitySelectorAllowed:@selector(accessibilityPerformPress)]);
        CHECK([second accessibilityPerformPress]);
        CHECK([action isEqual:@"ax-open"] && [value isEqual:@"1"]);
        NSAccessibilityCustomAction *next = second.accessibilityCustomActions.lastObject;
        CHECK(next.handler && next.handler() && [action isEqual:@"ax-next"]);
        window.modal = YES;
        CHECK(![first accessibilityPerformPress] && !page.accessibilityChildren.count && !next.handler());
        window.modal = NO;
        sinopia_accessibility(1, "Filtered", books + 1, 1, SIZE_MAX);
        CHECK(![second accessibilityPerformPress] && !next.handler());
        CHECK(!page.accessibilitySelectedChildren.count);
        sinopia_update("reader", options, "Chapter 1", 100, 0xffffff, 0);
        [window.contentView layoutSubtreeIfNeeded];
        SinopiaAXItem paragraphs[] = {
            ITEM("Beginning 🌒", .1, .05, .8, .2), ITEM("Next paragraph", .1, .4, .8, .2)
        };
        sinopia_accessibility(2, "Chapter 1", paragraphs, 2, 0);
        SinopiaAXParagraph *text = page.accessibilityChildren.firstObject;
        CHECK([text.accessibilityRole isEqual:NSAccessibilityStaticTextRole]);
        CHECK([text.accessibilityValue isEqual:@"Beginning 🌒"]);
        CHECK([text.accessibilityHelp isEqual:@"Current paragraph"]);
        CHECK(![page.accessibilityChildren.lastObject accessibilityHelp]);
        CHECK([text.accessibilityParent isEqual:page] && page.accessibilityChildren.count == 2);
        CHECK(text.accessibilityNumberOfCharacters == 12);
        NSRange range = [text accessibilityRangeForIndex:11];
        CHECK([[text accessibilityStringForRange:range] isEqual:@"🌒"]);
        CHECK(![text accessibilityStringForRange:NSMakeRange(1, NSUIntegerMax)]);
        CHECK(NSHeight(page.frame) == NSHeight(window.contentView.bounds) - NSHeight(app.footer.frame));
        CHECK(!app.footer.hidden && window.toolbar == app.toolbar);
        NSAccessibilityCustomAction *previous = page.accessibilityCustomActions.firstObject;
        CHECK(previous.handler && previous.handler() && [action isEqual:@"ax-previous"]);
        sinopia_accessibility(0, "", NULL, 0, 0);
        CHECK(!sinopiaPage && !page.superview && !text.isAccessibilityElement && !previous.handler());
        CHECK(![window.contentView.accessibilityChildren containsObject:page]);
    }
    return 0;
}
"""


def main():
    with tempfile.TemporaryDirectory() as tmp:
        source = Path(tmp) / "main.m"
        probe = Path(tmp) / "probe"
        source.write_text(MAIN, encoding="utf-8")
        subprocess.run([
            "xcrun", "clang", "-fobjc-arc", "-fblocks", "-I", SOURCE, source,
            "-framework", "AppKit", "-framework", "QuartzCore", "-o", probe,
        ], check=True)
        subprocess.run([probe], check=True, timeout=20)
    print("AppKit backup, recovery, shelf, reading text and accessibility action checks passed")


if __name__ == "__main__":
    main()
