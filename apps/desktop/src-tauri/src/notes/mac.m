// Notifications with a logo on them and a field to answer in. mac.rs calls this.

#import <UserNotifications/UserNotifications.h>

/// Without a text, the user clicked it.
typedef void (*OnAnswer)(const char *id, const char *text);

@interface Notes : NSObject <UNUserNotificationCenterDelegate>
@end

static Notes *notes;
static OnAnswer answered;

@implementation Notes
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)note
         withCompletionHandler:(void (^)(UNNotificationPresentationOptions))show {
    // Not with @available, whose helper Rust doesn't link in a release build.
    if ([NSProcessInfo.processInfo isOperatingSystemAtLeastVersion:(NSOperatingSystemVersion){11}]) show(UNNotificationPresentationOptionBanner | UNNotificationPresentationOptionList);
    else show(1 << 2); // the same by its old name, which newer SDKs warn about
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
    didReceiveNotificationResponse:(UNNotificationResponse *)response
             withCompletionHandler:(void (^)(void))done {
    NSString *text;
    if ([response isKindOfClass:UNTextInputNotificationResponse.class]) text = ((UNTextInputNotificationResponse *)response).userText;
    answered(response.notification.request.identifier.UTF8String, text.UTF8String);
    done();
}
@end

/// Does nothing outside an app bundle, where the system has no notifications for it.
void mdesk_notes_start(OnAnswer on) {
    if (![NSBundle.mainBundle.bundlePath hasSuffix:@".app"]) return;
    answered = on;
    notes = [Notes new];
    UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
    center.delegate = notes;
    UNNotificationAction *reply = [UNTextInputNotificationAction actionWithIdentifier:@"reply"
                                                                                title:@"Reply"
                                                                              options:UNNotificationActionOptionNone
                                                                 textInputButtonTitle:@"Send"
                                                                 textInputPlaceholder:@"Reply"];
    [center setNotificationCategories:[NSSet setWithObject:[UNNotificationCategory categoryWithIdentifier:@"reply"
                                                                                                  actions:@[ reply ]
                                                                                        intentIdentifiers:@[]
                                                                                                  options:UNNotificationCategoryOptionNone]]];
}

/// The same id again replaces the one before. `logo` is a PNG, or empty.
void mdesk_notes_show(
    const char *id, const char *app, const char *title, const char *body, const uint8_t *logo, size_t size, bool reply
) {
    @autoreleasepool {
        if (!notes) return;
        UNMutableNotificationContent *what = [UNMutableNotificationContent new];
        what.title = @(title);
        if (strcmp(app, title)) what.subtitle = @(app);
        what.body = @(body);
        what.threadIdentifier = @(app);
        if (reply) what.categoryIdentifier = @"reply";
        if (size) {
            // The system moves the file to a place of its own.
            NSString *name = [NSUUID.UUID.UUIDString stringByAppendingPathExtension:@"png"];
            NSURL *file = [NSURL fileURLWithPath:[NSTemporaryDirectory() stringByAppendingPathComponent:name]];
            [[NSData dataWithBytes:logo length:size] writeToURL:file atomically:NO];
            UNNotificationAttachment *picture = [UNNotificationAttachment attachmentWithIdentifier:@"logo" URL:file options:nil error:NULL];
            if (picture) what.attachments = @[ picture ];
        }
        UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:@(id) content:what trigger:nil];
        UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
        // Asks the user the first time only.
        [center requestAuthorizationWithOptions:UNAuthorizationOptionAlert
                              completionHandler:^(BOOL allowed, NSError *why) {
                                  if (!allowed) return NSLog(@"mDesk may not show notifications: %@", why);
                                  [center addNotificationRequest:request withCompletionHandler:nil];
                              }];
    }
}

void mdesk_notes_gone(const char *id) {
    @autoreleasepool {
        if (notes) [UNUserNotificationCenter.currentNotificationCenter removeDeliveredNotificationsWithIdentifiers:@[ @(id) ]];
    }
}
