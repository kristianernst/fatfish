#include <CoreFoundation/CoreFoundation.h>

// The recorder itself asks the person. A CLI argument alone cannot approve capture.
int fatfish_allow_walkthrough(const char *slug) {
    CFStringRef message = CFStringCreateWithFormat(NULL, NULL,
        CFSTR("Allow up to 30 minutes for “%s”? Your shared windows, interactions and optional narration stay on this Mac. Local agents can read this walkthrough. Stop at any time from the blue orb."), slug);
    if (!message) return 0;
    CFOptionFlags response = kCFUserNotificationCancelResponse;
    SInt32 result = CFUserNotificationDisplayAlert(60, kCFUserNotificationNoteAlertLevel,
        NULL, NULL, NULL, CFSTR("Start a Fatfish walkthrough?"), message,
        CFSTR("Cancel"), CFSTR("Allow"), NULL, &response);
    CFRelease(message);
    return result == 0 && response == kCFUserNotificationAlternateResponse;
}
