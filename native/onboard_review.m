// The journal writer owns this consent surface. No pipe message, focus
// change, or command-line flag can press Save or Discard on the user's behalf.
#import <AppKit/AppKit.h>

int fatfish_review_draft(const char *slug, const char *markdown, const char *retention) {
    @autoreleasepool {
        if (![NSThread isMainThread]) return 0;
        NSString *name = [NSString stringWithUTF8String:slug];
        NSString *detail = [NSString stringWithUTF8String:retention];
        NSString *brief = markdown ? [NSString stringWithUTF8String:markdown] : nil;
        if (!name || !detail || (markdown && !brief.length)) return 0;

        NSApplication *app = [NSApplication sharedApplication];
        [app setActivationPolicy:NSApplicationActivationPolicyAccessory];
        NSAlert *alert = [[NSAlert alloc] init];
        alert.messageText = brief ? @"Save this brief in Fatfish?" : @"Discard this Fatfish draft?";
        alert.informativeText = [NSString stringWithFormat:@"%@\n\n%@", name, detail];
        NSButton *accept = [alert addButtonWithTitle:brief ? @"Save Brief" : @"Discard"];
        accept.hasDestructiveAction = !brief;
        NSButton *cancel = [alert addButtonWithTitle:@"Cancel"];
        accept.keyEquivalent = @"";
        cancel.keyEquivalent = @"\r";
        if (brief) {
            NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:NSMakeRect(0, 0, 420, 238)];
            scroll.hasVerticalScroller = YES;
            scroll.borderType = NSBezelBorder;
            NSSize size = scroll.contentSize;
            NSTextView *text = [[NSTextView alloc] initWithFrame:NSMakeRect(0, 0, size.width, size.height)];
            text.editable = NO;
            text.richText = NO;
            text.verticallyResizable = YES;
            text.horizontallyResizable = NO;
            text.autoresizingMask = NSViewWidthSizable;
            text.textContainer.widthTracksTextView = YES;
            text.textContainerInset = NSMakeSize(8, 8);
            text.font = [NSFont systemFontOfSize:13];
            text.string = brief;
            scroll.documentView = text;
            alert.accessoryView = scroll;
        }
        alert.window.defaultButtonCell = cancel.cell;
        alert.window.title = @"Fatfish";
        alert.window.hidesOnDeactivate = NO;
        // Closing, dismissing, or ignoring the dialog always declines.
        NSTimer *timeout = [NSTimer timerWithTimeInterval:180 repeats:NO block:^(NSTimer *timer __unused) {
            [app abortModal];
        }];
        [[NSRunLoop mainRunLoop] addTimer:timeout forMode:NSModalPanelRunLoopMode];
        [app activate];
        NSModalResponse result = [alert runModal];
        [timeout invalidate];
        return result == NSAlertFirstButtonReturn;
    }
}
