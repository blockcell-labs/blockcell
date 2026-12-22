#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#include <string.h>

extern char *blockcell_plugin_request(uint64_t token, const char *request, bool search, uint8_t gesture);
extern void blockcell_plugin_request_free(char *reply);
extern void blockcell_revoke(uint64_t token);
extern bool blockcell_plugin_current(uint64_t token);
extern void blockcell_plugin_exited(uint64_t token);
extern void blockcell_launch_result(uint64_t token, uint8_t code);

typedef NS_ENUM(uint8_t, BCLaunch) {
    BCReady = 1, BCUnavailable = 2, BCFailed = 3, BCTimedOut = 4, BCEmpty = 5, BCStartupError = 6
};

static void compilePluginRules(void (^completion)(WKContentRuleList *, NSError *)) {
    static WKContentRuleList *cached;
    if (cached) { completion(cached, nil); return; }
    NSString *rules = @"[{\"trigger\":{\"url-filter\":\".*\"},\"action\":{\"type\":\"block\"}},"
        @"{\"trigger\":{\"url-filter\":\"^about:blank$\"},\"action\":{\"type\":\"ignore-previous-rules\"}},"
        @"{\"trigger\":{\"url-filter\":\"^data:text/javascript;base64,\",\"resource-type\":[\"script\"]},\"action\":{\"type\":\"ignore-previous-rules\"}},"
        @"{\"trigger\":{\"url-filter\":\"^data:text/css;base64,\",\"resource-type\":[\"style-sheet\"]},\"action\":{\"type\":\"ignore-previous-rules\"}}]";
    [WKContentRuleListStore.defaultStore compileContentRuleListForIdentifier:@"dev.blockcell.plugin.offline.v1"
        encodedContentRuleList:rules completionHandler:^(WKContentRuleList *compiled, NSError *error) {
            if (compiled && !error) cached = compiled;
            completion(compiled, error);
        }];
}

@interface BCPluginView : WKWebView
@end

@implementation BCPluginView
- (NSDragOperation)draggingEntered:(id<NSDraggingInfo>)sender { return NSDragOperationNone; }
- (NSDragOperation)draggingUpdated:(id<NSDraggingInfo>)sender { return NSDragOperationNone; }
- (BOOL)performDragOperation:(id<NSDraggingInfo>)sender { return NO; }
@end

static NSColor *previewColor(NSView *view, NSUInteger light, NSUInteger dark) {
    NSString *appearance = [view.effectiveAppearance bestMatchFromAppearancesWithNames:@[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]];
    NSUInteger rgb = [appearance isEqual:NSAppearanceNameDarkAqua] ? dark : light;
    return [NSColor colorWithSRGBRed:(rgb >> 16) / 255.0 green:((rgb >> 8) & 255) / 255.0 blue:(rgb & 255) / 255.0 alpha:1];
}

@interface BCPreviewPanel : NSView
@end

@implementation BCPreviewPanel
- (void)drawRect:(NSRect)dirtyRect {
    NSBezierPath *outline = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(self.bounds, .5, .5) xRadius:14 yRadius:14];
    [previewColor(self, 0xfffdf9, 0x0e141e) setFill];
    [outline fill];
    [outline addClip];
    [previewColor(self, 0xf9f5ed, 0x121a26) setFill];
    NSRectFill(NSMakeRect(0, 0, NSWidth(self.bounds), 53));
    [previewColor(self, 0xece8e2, 0x202733) setFill];
    NSRectFill(NSMakeRect(0, 53, NSWidth(self.bounds), 1));
    NSRectFill(NSMakeRect(0, NSHeight(self.bounds) - 46, NSWidth(self.bounds), 1));
    [previewColor(self, 0xdcd6cd, 0x303a49) setStroke];
    [outline stroke];
}
@end

@interface BCPreviewButton : NSButton
@end

@implementation BCPreviewButton
- (void)drawRect:(NSRect)dirtyRect {
    NSBezierPath *shape = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(self.bounds, .5, .5) xRadius:8 yRadius:8];
    NSGradient *fill = [[NSGradient alloc] initWithStartingColor:previewColor(self, 0xc44a08, 0xc44a08) endingColor:previewColor(self, 0xad3905, 0xad3905)];
    [fill drawInBezierPath:shape angle:self.isFlipped ? 90 : -90];
    if (self.highlighted) {
        [[NSColor.blackColor colorWithAlphaComponent:.12] setFill];
        [shape fill];
    }
    NSDictionary *style = @{NSFontAttributeName: [NSFont systemFontOfSize:12 weight:NSFontWeightSemibold],
        NSForegroundColorAttributeName: NSColor.whiteColor};
    NSSize size = [self.title sizeWithAttributes:style];
    [self.title drawAtPoint:NSMakePoint(round(NSMidX(self.bounds) - size.width / 2), round(NSMidY(self.bounds) - size.height / 2)) withAttributes:style];
}
- (void)drawFocusRingMask {
    [[NSBezierPath bezierPathWithRoundedRect:self.bounds xRadius:8 yRadius:8] fill];
}
@end

@interface BCPluginWindow : NSObject <NSWindowDelegate, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandlerWithReply>
@property(nonatomic, strong) NSWindow *window;
@property(nonatomic, strong) WKWebView *view;
@property(nonatomic) BOOL started;
@property(nonatomic) BOOL rulesInstalled;
@property(nonatomic) BOOL ready;
@property(nonatomic) BOOL temporary;
@property(nonatomic) BOOL standalone;
@property(nonatomic, copy) NSString *sizeKey;
@property(nonatomic) NSTimeInterval opened;
@property(nonatomic, strong) NSButton *acceptButton;
@property(nonatomic, strong) NSUserDefaults *previewDefaults;
@property(nonatomic, strong) NSTimer *progressTimer;
@property(nonatomic) uint64_t layoutSequence;
@property(nonatomic, copy) NSString *challenge;
@property(nonatomic) uint64_t token;
@property(nonatomic) NSUInteger pendingStorage;
@property(nonatomic) NSTimeInterval gestureDeadline;
@property(nonatomic) uint8_t gesture;
@property(nonatomic) BOOL searching;
@property(nonatomic, strong) dispatch_queue_t storageQueue;
@property(nonatomic, strong) dispatch_queue_t searchQueue;
@end

static BCPluginWindow *activePlugin;
static NSString *const BCPreviewAcknowledged = @"plugin.preview.noticeAcknowledged";

@implementation BCPluginWindow
- (void)showPreviewContent {
    self.acceptButton = nil;
    self.window.contentView = self.view;
    [self.window makeFirstResponder:self.view];
}

- (void)acceptPreview:(id)sender {
    if (self != activePlugin || !self.ready || !self.view || !blockcell_plugin_current(self.token)) return;
    [self.previewDefaults setBool:YES forKey:BCPreviewAcknowledged];
    [self showPreviewContent];
}

- (void)centerPanel:(NSView *)panel {
    NSView *root = [[NSView alloc] initWithFrame:self.window.contentView.bounds];
    self.window.contentView = root;
    panel.translatesAutoresizingMaskIntoConstraints = NO;
    [root addSubview:panel];
    [NSLayoutConstraint activateConstraints:@[
        [panel.centerXAnchor constraintEqualToAnchor:root.centerXAnchor],
        [panel.centerYAnchor constraintEqualToAnchor:root.centerYAnchor],
    ]];
}

- (void)presentPreviewNotice {
    BCPreviewPanel *panel = [BCPreviewPanel new];
    [panel.widthAnchor constraintEqualToConstant:470].active = YES;
    [panel.heightAnchor constraintEqualToConstant:174].active = YES;
    [self centerPanel:panel];
    NSView *root = self.window.contentView;
    root.wantsLayer = YES;
    root.layer.backgroundColor = previewColor(root, 0xb9b3a7, 0x06080d).CGColor;
    panel.wantsLayer = YES;
    NSShadow *shadow = [NSShadow new];
    shadow.shadowColor = [NSColor.blackColor colorWithAlphaComponent:.2];
    shadow.shadowOffset = NSMakeSize(0, -8);
    shadow.shadowBlurRadius = 24;
    panel.shadow = shadow;
    NSImageView *shield = [NSImageView imageViewWithImage:[NSImage imageWithSystemSymbolName:@"shield.lefthalf.fill" accessibilityDescription:nil]];
    shield.contentTintColor = previewColor(panel, 0xe2570c, 0xf97316);
    shield.frame = NSMakeRect(14, 143, 18, 18);
    [panel addSubview:shield];
    NSTextField *heading = [NSTextField labelWithString:@"插件预览"];
    heading.font = [NSFont systemFontOfSize:14 weight:NSFontWeightSemibold];
    heading.textColor = previewColor(panel, 0x241c14, 0xe9eef8);
    heading.frame = NSMakeRect(38, 141, 412, 21);
    [panel addSubview:heading];
    NSTextField *message = [NSTextField wrappingLabelWithString:@"当前为模拟环境，关闭窗口后将清空预览数据。\n请勿输入密码或其他敏感信息。"];
    message.font = [NSFont systemFontOfSize:13];
    message.textColor = previewColor(panel, 0x5c5245, 0xa4b0c4);
    NSMutableParagraphStyle *paragraph = [NSMutableParagraphStyle new];
    paragraph.lineSpacing = 5;
    NSMutableAttributedString *body = [message.attributedStringValue mutableCopy];
    [body addAttribute:NSParagraphStyleAttributeName value:paragraph range:NSMakeRange(0, body.length)];
    message.attributedStringValue = body;
    message.frame = NSMakeRect(12, 68, 446, 44);
    [panel addSubview:message];
    BCPreviewButton *accept = [BCPreviewButton buttonWithTitle:@"确定" target:self action:@selector(acceptPreview:)];
    accept.bordered = NO;
    accept.keyEquivalent = @"\r";
    accept.frame = NSMakeRect(392, 12, 64, 30);
    [panel addSubview:accept];
    self.acceptButton = accept;
    [self.window makeFirstResponder:accept];
}

- (void)finishPreviewLoading {
    if (self != activePlugin || !self.ready || !self.view || !blockcell_plugin_current(self.token)) return;
    if (self.temporary || [self.previewDefaults boolForKey:BCPreviewAcknowledged]) [self showPreviewContent];
    else [self presentPreviewNotice];
}

- (void)loadPreview:(NSDictionary *)identity {
    NSImage *symbol = [NSImage imageWithSystemSymbolName:identity[@"symbol"] accessibilityDescription:nil];
    NSImageView *badge = [NSImageView imageViewWithImage:symbol ?: [NSImage imageWithSystemSymbolName:@"square.grid.2x2" accessibilityDescription:nil]];
    badge.imageScaling = NSImageScaleProportionallyUpOrDown;
    [badge.widthAnchor constraintEqualToConstant:42].active = YES;
    [badge.heightAnchor constraintEqualToConstant:42].active = YES;
    unsigned int rgb = 0;
    [[NSScanner scannerWithString:[identity[@"color"] substringFromIndex:1]] scanHexInt:&rgb];
    badge.contentTintColor = [NSColor colorWithSRGBRed:(rgb >> 16)/255.0 green:((rgb >> 8)&255)/255.0 blue:(rgb&255)/255.0 alpha:1];
    NSTextField *name = [NSTextField labelWithString:identity[@"name"]];
    name.font = [NSFont systemFontOfSize:15 weight:NSFontWeightSemibold];
    name.lineBreakMode = NSLineBreakByTruncatingTail;
    [name.widthAnchor constraintLessThanOrEqualToConstant:360].active = YES;
    NSView *track = [NSView new];
    track.wantsLayer = YES;
    track.layer.backgroundColor = NSColor.separatorColor.CGColor;
    track.layer.cornerRadius = 2;
    track.layer.masksToBounds = YES;
    [track.widthAnchor constraintEqualToConstant:180].active = YES;
    [track.heightAnchor constraintEqualToConstant:4].active = YES;
    NSView *fill = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 8, 4)];
    fill.wantsLayer = YES;
    fill.layer.backgroundColor = badge.contentTintColor.CGColor;
    [track addSubview:fill];
    NSStackView *panel = [NSStackView stackViewWithViews:@[badge, name, track]];
    panel.orientation = NSUserInterfaceLayoutOrientationVertical;
    panel.alignment = NSLayoutAttributeCenterX;
    panel.spacing = 14;
    [self centerPanel:panel];
    [self.window makeKeyAndOrderFront:nil];
    self.opened = NSProcessInfo.processInfo.systemUptime;
    __weak BCPluginWindow *pending = self;
    self.progressTimer = [NSTimer scheduledTimerWithTimeInterval:1.0/60 repeats:YES block:^(NSTimer *timer) {
        BCPluginWindow *host = pending;
        if (!host.view || host != activePlugin) { [timer invalidate]; return; }
        NSTimeInterval elapsed = NSProcessInfo.processInfo.systemUptime - host.opened;
        if (!host.ready || elapsed < .25) {
            [fill setFrameSize:NSMakeSize(8 + 164 * elapsed / (elapsed + .16), 4)];
            return;
        }
        [timer invalidate];
        host.progressTimer = nil;
        [NSAnimationContext runAnimationGroup:^(NSAnimationContext *context) {
            context.duration = NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion ? 0 : .15;
            [fill.animator setFrameSize:NSMakeSize(180, 4)];
            panel.animator.alphaValue = 0;
        } completionHandler:^{ [pending finishPreviewLoading]; }];
    }];
}

- (BOOL)reserveRequest:(BOOL)search bytes:(NSUInteger)bytes {
    if (self != activePlugin || !blockcell_plugin_current(self.token) || !bytes) return NO;
    if (search) {
        if (!self.searchQueue || self.searching || bytes > 4096) return NO;
        self.searching = YES;
    } else {
        if (!self.storageQueue || self.pendingStorage >= 8 || bytes > 400 * 1024) return NO;
        self.pendingStorage++;
    }
    return YES;
}

- (void)finishRequest:(BOOL)search {
    if (search) self.searching = NO;
    else if (self.pendingStorage) self.pendingStorage--;
}

- (uint8_t)lifecycleResult:(NSString *)message {
    if (self != activePlugin || !self.challenge || !blockcell_plugin_current(self.token)) return 0;
    uint8_t result = 0;
    if ([message isEqualToString:[self.challenge stringByAppendingString:@":ready"]]) result = BCReady;
    if ([message isEqualToString:[self.challenge stringByAppendingString:@":failed"]]) result = BCFailed;
    if (self.standalone && [message isEqualToString:[self.challenge stringByAppendingString:@":empty"]]) result = BCEmpty;
    if (self.standalone && [message isEqualToString:[self.challenge stringByAppendingString:@":startupError"]]) result = BCStartupError;
    if (result) self.challenge = nil;
    return result;
}

- (void)userContentController:(WKUserContentController *)controller didReceiveScriptMessage:(WKScriptMessage *)message replyHandler:(void (^)(id, NSString *))reply {
    if (activePlugin != self || !self.view || self.view != message.webView || !message.frameInfo.isMainFrame ||
        !self.started || !blockcell_plugin_current(self.token) || ![message.body isKindOfClass:NSString.class]) {
        reply(nil, @"插件会话无效");
        return;
    }
    if ([message.name isEqualToString:@"blockcellGesture"]) {
        if (self.ready && self.view.window.isKeyWindow && message.world == WKContentWorld.defaultClientWorld) {
            self.gesture = [message.body isEqualToString:@"paste"] ? 2 : [message.body isEqualToString:@"click"] ? 1 : 0;
            self.gestureDeadline = NSProcessInfo.processInfo.systemUptime + 0.6;
        }
        reply(@YES, nil);
        return;
    }
    if ([message.name isEqualToString:@"blockcellLifecycle"]) {
        uint8_t result = [self lifecycleResult:message.body];
        if (!result) { reply(nil, @"启动回执无效"); return; }
        reply(@YES, nil);
        if (result == BCReady) {
            self.ready = YES;
            blockcell_launch_result(self.token, BCReady);
        } else {
            [self showError:result];
        }
        return;
    }
    BOOL search = [message.name isEqualToString:@"blockcellSearch"];
    NSString *request = message.body;
    NSUInteger bytes = [request lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
    if ((!search && ![message.name isEqualToString:@"blockcellStorage"]) ||
        ![self reserveRequest:search bytes:bytes]) {
        reply(nil, search && self.searching ? @"已有搜索正在进行，请稍后重试" : @"插件请求无效或过于频繁");
        return;
    }
    uint64_t token = self.token;
    uint8_t gesture = self.gesture;
    NSTimeInterval deadline = self.gestureDeadline;
    self.gesture = 0;
    __weak BCPluginWindow *owner = self;
    dispatch_async(search ? self.searchQueue : self.storageQueue, ^{
        const char *body = request.UTF8String;
        char *response = body && strlen(body) == bytes && blockcell_plugin_current(token)
            ? blockcell_plugin_request(token, body, search, NSProcessInfo.processInfo.systemUptime <= deadline ? gesture : 0) : NULL;
        NSString *json = response ? [NSString stringWithUTF8String:response] : nil;
        blockcell_plugin_request_free(response);
        dispatch_async(dispatch_get_main_queue(), ^{
            BCPluginWindow *host = owner;
            [host finishRequest:search];
            if (host && activePlugin == host && host.view && json && blockcell_plugin_current(token)) reply(json, nil);
            else reply(nil, @"插件会话已结束");
        });
    });
}

- (void)revoke {
    self.challenge = nil;
    self.searchQueue = nil;
    self.storageQueue = nil;
    blockcell_revoke(self.token);
    [self.view.configuration.userContentController removeScriptMessageHandlerForName:@"blockcellLifecycle"];
    [self.view.configuration.userContentController removeScriptMessageHandlerForName:@"blockcellStorage"];
    [self.view.configuration.userContentController removeScriptMessageHandlerForName:@"blockcellGesture" contentWorld:WKContentWorld.defaultClientWorld];
    [self.view.configuration.userContentController removeScriptMessageHandlerForName:@"blockcellSearch"];
}

- (BOOL)allowInitialURL:(NSString *)url mainFrame:(BOOL)mainFrame {
    if (self.started || !mainFrame || !blockcell_plugin_current(self.token) || ![url isEqualToString:@"about:blank"]) return NO;
    self.started = YES;
    return YES;
}

- (void)webView:(WKWebView *)webView decidePolicyForNavigationAction:(WKNavigationAction *)action decisionHandler:(void (^)(WKNavigationActionPolicy))decide {
    BOOL initial = self == activePlugin && self.view == webView && self.rulesInstalled &&
        [self allowInitialURL:action.request.URL.absoluteString mainFrame:action.targetFrame.isMainFrame];
    decide(initial ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}

- (WKWebView *)webView:(WKWebView *)webView createWebViewWithConfiguration:(WKWebViewConfiguration *)configuration forNavigationAction:(WKNavigationAction *)action windowFeatures:(WKWindowFeatures *)features {
    return nil;
}

- (void)webView:(WKWebView *)webView runOpenPanelWithParameters:(WKOpenPanelParameters *)parameters initiatedByFrame:(WKFrameInfo *)frame completionHandler:(void (^)(NSArray<NSURL *> *))completion {
    completion(nil);
}

- (void)webView:(WKWebView *)webView requestMediaCapturePermissionForOrigin:(WKSecurityOrigin *)origin initiatedByFrame:(WKFrameInfo *)frame type:(WKMediaCaptureType)type decisionHandler:(void (^)(WKPermissionDecision))decide API_AVAILABLE(macos(12.0)) {
    decide(WKPermissionDecisionDeny);
}

- (void)webView:(WKWebView *)webView navigationAction:(WKNavigationAction *)action didBecomeDownload:(WKDownload *)download API_AVAILABLE(macos(11.3)) {
    [download cancel:nil];
}

- (void)webView:(WKWebView *)webView navigationResponse:(WKNavigationResponse *)response didBecomeDownload:(WKDownload *)download API_AVAILABLE(macos(11.3)) {
    [download cancel:nil];
}

- (void)disposeView:(BOOL)notify {
    [self.progressTimer invalidate];
    self.progressTimer = nil;
    self.acceptButton = nil;
    if (self.sizeKey && self.view && !(self.window.styleMask & NSWindowStyleMaskFullScreen)) {
        [NSUserDefaults.standardUserDefaults setObject:NSStringFromSize(self.window.contentView.bounds.size) forKey:self.sizeKey];
    }
    [self revoke];
    WKWebView *view = self.view;
    view.navigationDelegate = nil;
    view.UIDelegate = nil;
    if (notify) [view evaluateJavaScript:@"window.stopPlugin?.()" completionHandler:nil];
    [view stopLoading];
    [view removeFromSuperview];
    self.window.contentView = nil;
    self.view = nil;
}

- (void)windowWillClose:(NSNotification *)notification {
    [self disposeView:YES];
    self.window.delegate = nil;
    if (activePlugin == self) activePlugin = nil;
}

- (void)showError:(BCLaunch)reason {
    if (!self.view || self != activePlugin) return;
    blockcell_launch_result(self.token, reason);
    [self disposeView:NO];
    if (!self.standalone) {
        self.window.delegate = nil;
        activePlugin = nil;
        return;
    }
    NSString *message = @"插件未能启动或已退出。请关闭窗口，检查插件入口后重试。";
    if (reason == BCEmpty) message = @"预览未生成界面，请检查视图是否在挂载时显示内容。";
    if (reason == BCStartupError) message = @"预览初始化出现未处理的错误，请检查异步任务和可用的接口。";
    if (reason == BCUnavailable) message = @"系统 WebKit 未能加载页面。请关闭窗口，重启桌面端后重试。";
    if (reason == BCTimedOut) message = @"插件启动超过 5 秒，已停止加载。请关闭窗口后重试。";
    NSTextField *label = [NSTextField wrappingLabelWithString:message];
    label.alignment = NSTextAlignmentCenter;
    self.window.contentView = label;
}

- (void)checkActivation {
    if (!self.view || self != activePlugin || self.ready) return;
    [self showError:self.started ? BCTimedOut : BCUnavailable];
}

- (void)webViewWebContentProcessDidTerminate:(WKWebView *)webView {
    NSLog(@"BlockCell plugin: WebKit content process terminated (navigation started: %d)", self.started);
    if (self.ready && self == activePlugin && self.view == webView) blockcell_plugin_exited(self.token);
    [self showError:self.ready ? BCFailed : BCUnavailable];
}

- (void)webView:(WKWebView *)webView didFailProvisionalNavigation:(WKNavigation *)navigation withError:(NSError *)error {
    NSLog(@"BlockCell plugin: provisional navigation failed: %@ %ld", error.domain, (long)error.code);
    [self showError:BCUnavailable];
}

- (void)webView:(WKWebView *)webView didFailNavigation:(WKNavigation *)navigation withError:(NSError *)error {
    NSLog(@"BlockCell plugin: navigation failed: %@ %ld", error.domain, (long)error.code);
    [self showError:BCUnavailable];
}
@end

void blockcell_plugin_close(uint64_t token) {
    BCPluginWindow *host = activePlugin;
    if (!host || host.token != token) return;
    [host disposeView:YES];
    host.window.delegate = nil;
    [host.window close];
    activePlugin = nil;
}

void blockcell_plugin_command(uint64_t token, const char *identifier, void *context, void (*complete)(void *, bool)) {
    BCPluginWindow *host = activePlugin;
    if (!host.ready || !host.view || host.token != token || !blockcell_plugin_current(token)) {
        complete(context, false);
        return;
    }
    __block BOOL finished = NO;
    void (^finish)(BOOL) = ^(BOOL success) {
        if (finished) return;
        finished = YES;
        complete(context, success && blockcell_plugin_current(token));
    };
    [host.view callAsyncJavaScript:@"await window.runPluginCommand(command); return true;"
        arguments:@{@"command": [NSString stringWithUTF8String:identifier]} inFrame:nil inContentWorld:WKContentWorld.pageWorld
        completionHandler:^(id result, NSError *error) { finish(!error && [result isEqual:@YES]); }];
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{ finish(NO); });
}

static NSRect workspaceFrame(NSRect bounds, BOOL flipped, double left, double top, double width, double height) {
    if (!(left >= 0 && top >= 0 && width > 0 && height > 0 && left + width <= 1.000001 && top + height <= 1.000001)) return NSZeroRect;
    CGFloat origin = flipped ? NSMinY(bounds) + top * NSHeight(bounds) : NSMaxY(bounds) - (top + height) * NSHeight(bounds);
    return NSIntersectionRect(bounds, NSMakeRect(NSMinX(bounds) + left * NSWidth(bounds), origin,
        width * NSWidth(bounds), height * NSHeight(bounds)));
}

bool blockcell_plugin_layout(uint64_t token, void *parent, uint64_t sequence, double left, double top, double width, double height) {
    BCPluginWindow *host = activePlugin;
    if (!host.ready || !host.view || host.token != token || !blockcell_plugin_current(token)) return false;
    if (host.standalone || sequence <= host.layoutSequence) return true;
    host.layoutSequence = sequence;
    WKWebView *view = host.view;
    if (!parent) {
        host.standalone = YES;
        [view removeFromSuperview];
        host.window.contentView = view;
        view.hidden = NO;
        [host.window makeKeyAndOrderFront:nil];
        return true;
    }
    NSView *main = (__bridge NSView *)parent;
    if (!main.window) return false;
    NSRect frame = workspaceFrame(main.bounds, main.isFlipped, left, top, width, height);
    if (NSIsEmptyRect(frame)) {
        view.hidden = YES;
        return width == 0 && height == 0;
    }
    NSView *container = main.window.contentView;
    BOOL attaching = view.superview != container;
    if (attaching) {
        host.window.contentView = nil;
        view.autoresizingMask = NSViewNotSizable;
    }
    view.frame = [main convertRect:frame toView:container];
    if (attaching) [container addSubview:view positioned:NSWindowAbove relativeTo:nil];
    view.hidden = NO;
    return true;
}

void blockcell_plugin_show(const char *html, const char *title, uint64_t token, bool storage, bool search, bool preview, bool temporary, bool dark, uint32_t width, uint32_t height) {
    if (!blockcell_plugin_current(token)) return;
    if (activePlugin && (activePlugin.token != token || !activePlugin.view)) blockcell_plugin_close(activePlugin.token);
    if (activePlugin) {
        if (activePlugin.standalone) [activePlugin.window makeKeyAndOrderFront:nil];
        if (activePlugin.ready) blockcell_launch_result(token, BCReady);
        return;
    }
    BCPluginWindow *host = [BCPluginWindow new];
    host.token = token;
    host.standalone = preview;
    host.temporary = temporary;
    activePlugin = host;
    NSDictionary *identity = [NSJSONSerialization JSONObjectWithData:[[NSString stringWithUTF8String:title] dataUsingEncoding:NSUTF8StringEncoding] options:0 error:nil];
    NSSize initial = NSMakeSize(1080, 720);
    if (!preview && width > 0 && height > 0 && width <= 8192 && height <= 8192) initial = NSMakeSize(width, height);
    host.window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, initial.width, initial.height)
        styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable | NSWindowStyleMaskResizable | NSWindowStyleMaskMiniaturizable
        backing:NSBackingStoreBuffered defer:NO];
    host.window.releasedWhenClosed = NO;
    host.window.title = [NSString stringWithFormat:@"%@ · %@", identity[@"name"], temporary ? @"预览 · 临时数据" : preview ? @"模拟试用" : @"独立窗口"];
    if (preview) {
        host.previewDefaults = NSUserDefaults.standardUserDefaults;
        host.window.appearance = [NSAppearance appearanceNamed:dark ? NSAppearanceNameDarkAqua : NSAppearanceNameAqua];
        host.sizeKey = [@"plugin.preview.size." stringByAppendingString:identity[@"id"]];
        NSRect screen = NSScreen.mainScreen.visibleFrame;
        NSSize available = [host.window contentRectForFrameRect:NSMakeRect(0, 0, screen.size.width * .9, screen.size.height * .88)].size;
        NSSize minimum = NSMakeSize(MIN(640, available.width), MIN(420, available.height));
        host.window.contentMinSize = minimum;
        NSString *saved = [NSUserDefaults.standardUserDefaults stringForKey:host.sizeKey];
        NSSize size = saved ? NSSizeFromString(saved) : NSMakeSize(1080, 720);
        [host.window setContentSize:NSMakeSize(MAX(minimum.width, MIN(available.width, size.width)), MAX(minimum.height, MIN(available.height, size.height)))];
        [host.window setFrameOrigin:NSMakePoint(NSMidX(screen) - NSWidth(host.window.frame)/2, NSMidY(screen) - NSHeight(host.window.frame)/2)];
    } else [host.window center];
    host.window.delegate = host;
    WKWebViewConfiguration *config = [WKWebViewConfiguration new];
    config.websiteDataStore = [WKWebsiteDataStore nonPersistentDataStore];
    config.preferences.javaScriptCanOpenWindowsAutomatically = NO;
    host.challenge = NSUUID.UUID.UUIDString;
    [config.userContentController addScriptMessageHandlerWithReply:host contentWorld:WKContentWorld.pageWorld name:@"blockcellLifecycle"];
    if ((!preview || temporary) && (storage || search)) {
        WKContentWorld *isolated = WKContentWorld.defaultClientWorld;
        [config.userContentController addScriptMessageHandlerWithReply:host contentWorld:isolated name:@"blockcellGesture"];
        NSString *gestures = @"(()=>{const send=name=>window.webkit.messageHandlers.blockcellGesture.postMessage(name).catch(()=>{}); for(const name of ['click','paste']) addEventListener(name,event=>{if(event.isTrusted){send(name);setTimeout(()=>send('end'),0);}},true);})();";
        [config.userContentController addUserScript:[[WKUserScript alloc] initWithSource:gestures injectionTime:WKUserScriptInjectionTimeAtDocumentStart forMainFrameOnly:YES inContentWorld:isolated]];
        if (search) {
            host.searchQueue = dispatch_queue_create("dev.blockcell.plugins.search", DISPATCH_QUEUE_SERIAL);
            [config.userContentController addScriptMessageHandlerWithReply:host contentWorld:WKContentWorld.pageWorld name:@"blockcellSearch"];
        }
        if (storage) {
            host.storageQueue = dispatch_queue_create("dev.blockcell.plugins.storage", DISPATCH_QUEUE_SERIAL);
            [config.userContentController addScriptMessageHandlerWithReply:host contentWorld:WKContentWorld.pageWorld name:@"blockcellStorage"];
        }
    }
    host.view = [[BCPluginView alloc] initWithFrame:host.window.contentView.bounds configuration:config];
    host.view.navigationDelegate = host;
    host.view.UIDelegate = host;
    if (preview) [host loadPreview:identity];
    else host.window.contentView = host.view;
    NSString *page = [NSString stringWithUTF8String:html];
    NSRange placeholder = [page rangeOfString:@"__LIFECYCLE__"];
    NSString *document = placeholder.location == NSNotFound ? nil : [page stringByReplacingCharactersInRange:placeholder withString:host.challenge];
    __weak BCPluginWindow *pending = host;
    compilePluginRules(^(WKContentRuleList *rules, NSError *error) {
        BCPluginWindow *current = pending;
        if (!current.view || current != activePlugin || !blockcell_plugin_current(token)) return;
        if (!rules || error || !document) {
            NSLog(@"BlockCell plugin: resource policy unavailable: %@ %ld", error.domain, (long)error.code);
            [current showError:BCUnavailable];
            return;
        }
        [current.view.configuration.userContentController addContentRuleList:rules];
        current.rulesInstalled = YES;
        [current.view loadHTMLString:document baseURL:nil];
    });
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        [pending checkActivation];
    });
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 15 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        BCPluginWindow *current = pending;
        if (current && !current.standalone && !current.layoutSequence) blockcell_plugin_close(token);
    });
}
