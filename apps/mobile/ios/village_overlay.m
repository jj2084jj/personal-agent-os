#import <Foundation/Foundation.h>
#import <UIKit/UIKit.h>
#import <WebKit/WebKit.h>
#import "village_config.h"

static UIWindow *pao_find_active_window(void) {
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (![scene isKindOfClass:[UIWindowScene class]]) {
            continue;
        }
        UIWindowScene *windowScene = (UIWindowScene *)scene;
        for (UIWindow *window in windowScene.windows) {
            if (window.isKeyWindow) {
                return window;
            }
        }
        if (windowScene.windows.count > 0) {
            return windowScene.windows.firstObject;
        }
    }
    return nil;
}

@interface PAOVillageOverlayManager : NSObject <WKNavigationDelegate>
@property (nonatomic, strong) NSURL *targetURL;
@property (nonatomic, weak) UIWindow *attachedWindow;
@property (nonatomic, strong) UIButton *floatingButton;
@property (nonatomic, strong) UIView *overlayContainer;
@property (nonatomic, strong) WKWebView *webView;
@property (nonatomic, strong) UIActivityIndicatorView *spinner;
@property (nonatomic, strong) UIView *errorContainer;
@property (nonatomic, strong) UILabel *errorLabel;
@property (nonatomic, assign) BOOL hasLoadedOnce;
@property (nonatomic, assign) NSInteger attachRetries;
@end

@implementation PAOVillageOverlayManager

+ (void)load {
    @autoreleasepool {
        NSNotificationCenter *nc = NSNotificationCenter.defaultCenter;
        [nc addObserverForName:UIApplicationDidFinishLaunchingNotification
                        object:nil
                         queue:NSOperationQueue.mainQueue
                    usingBlock:^(__unused NSNotification *note) {
            [[PAOVillageOverlayManager shared] installWithURLString:PAO_DEFAULT_VILLAGE_URL];
        }];
        [nc addObserverForName:UISceneDidActivateNotification
                        object:nil
                         queue:NSOperationQueue.mainQueue
                    usingBlock:^(__unused NSNotification *note) {
            [[PAOVillageOverlayManager shared] installWithURLString:PAO_DEFAULT_VILLAGE_URL];
        }];
    }
}

+ (instancetype)shared {
    static PAOVillageOverlayManager *instance = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        instance = [[PAOVillageOverlayManager alloc] init];
    });
    return instance;
}

- (void)installWithURLString:(NSString *)urlString {
    NSURL *url = [NSURL URLWithString:urlString];
    if (!url) {
        return;
    }
    self.targetURL = url;
    self.attachRetries = 0;
    [self tryAttachToWindow];
}

- (void)tryAttachToWindow {
    UIWindow *window = pao_find_active_window();
    if (!window) {
        if (self.attachRetries < 40) {
            self.attachRetries += 1;
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(0.25 * NSEC_PER_SEC)),
                           dispatch_get_main_queue(), ^{
                [self tryAttachToWindow];
            });
        }
        return;
    }

    if (self.attachedWindow == window && self.floatingButton.superview == window) {
        return;
    }

    self.attachedWindow = window;
    [self setupFloatingButtonInWindow:window];
    [self setupOverlayContainerInWindow:window];
}

- (void)setupFloatingButtonInWindow:(UIWindow *)window {
    [self.floatingButton removeFromSuperview];

    UIButton *btn = [UIButton buttonWithType:UIButtonTypeSystem];
    [btn setTitle:@"3D 마을" forState:UIControlStateNormal];
    [btn setTitleColor:UIColor.whiteColor forState:UIControlStateNormal];
    btn.titleLabel.font = [UIFont systemFontOfSize:13.5 weight:UIFontWeightSemibold];
    btn.backgroundColor = [UIColor colorWithRed:0.18 green:0.39 blue:0.31 alpha:0.94];
    btn.layer.cornerRadius = 18.0;
    btn.layer.borderWidth = 1.0;
    btn.layer.borderColor = [UIColor colorWithWhite:1.0 alpha:0.25].CGColor;
    btn.layer.shadowColor = UIColor.blackColor.CGColor;
    btn.layer.shadowOpacity = 0.24;
    btn.layer.shadowOffset = CGSizeMake(0, 3);
    btn.layer.shadowRadius = 6.0;

    CGFloat btnWidth = 84.0;
    CGFloat btnHeight = 36.0;
    UIEdgeInsets safe = window.safeAreaInsets;
    CGFloat startX = MAX(14.0, window.bounds.size.width - btnWidth - 14.0);
    CGFloat startY = MAX(56.0, safe.top + 54.0);
    btn.frame = CGRectMake(startX, startY, btnWidth, btnHeight);
    btn.autoresizingMask = UIViewAutoresizingFlexibleLeftMargin | UIViewAutoresizingFlexibleBottomMargin;

    [btn addTarget:self action:@selector(openVillage) forControlEvents:UIControlEventTouchUpInside];

    UIPanGestureRecognizer *pan = [[UIPanGestureRecognizer alloc] initWithTarget:self
                                                                          action:@selector(handleButtonPan:)];
    [btn addGestureRecognizer:pan];

    [window addSubview:btn];
    self.floatingButton = btn;
}

- (void)handleButtonPan:(UIPanGestureRecognizer *)gesture {
    UIView *btn = gesture.view;
    UIWindow *window = self.attachedWindow;
    if (!btn || !window) {
        return;
    }
    CGPoint translation = [gesture translationInView:window];
    UIEdgeInsets safe = window.safeAreaInsets;
    CGFloat halfW = btn.bounds.size.width * 0.5;
    CGFloat halfH = btn.bounds.size.height * 0.5;
    CGFloat minX = safe.left + halfW + 8.0;
    CGFloat maxX = window.bounds.size.width - safe.right - halfW - 8.0;
    CGFloat minY = safe.top + halfH + 8.0;
    CGFloat maxY = window.bounds.size.height - safe.bottom - halfH - 8.0;

    CGFloat nextX = MIN(MAX(btn.center.x + translation.x, minX), maxX);
    CGFloat nextY = MIN(MAX(btn.center.y + translation.y, minY), maxY);
    btn.center = CGPointMake(nextX, nextY);
    [gesture setTranslation:CGPointZero inView:window];
}

- (void)setupOverlayContainerInWindow:(UIWindow *)window {
    [self.overlayContainer removeFromSuperview];

    UIView *container = [[UIView alloc] initWithFrame:window.bounds];
    container.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    container.backgroundColor = [UIColor colorWithRed:0.96 green:0.95 blue:0.91 alpha:1.0];
    container.hidden = YES;
    container.alpha = 0.0;

    // Top navigation bar
    UIView *topBar = [[UIView alloc] init];
    topBar.translatesAutoresizingMaskIntoConstraints = NO;
    topBar.backgroundColor = [UIColor colorWithRed:0.97 green:0.96 blue:0.93 alpha:0.98];
    [container addSubview:topBar];

    UIView *divider = [[UIView alloc] init];
    divider.translatesAutoresizingMaskIntoConstraints = NO;
    divider.backgroundColor = [UIColor colorWithWhite:0.0 alpha:0.10];
    [topBar addSubview:divider];

    UIButton *backBtn = [UIButton buttonWithType:UIButtonTypeSystem];
    backBtn.translatesAutoresizingMaskIntoConstraints = NO;
    [backBtn setTitle:@"← 채팅으로" forState:UIControlStateNormal];
    [backBtn setTitleColor:[UIColor colorWithRed:0.16 green:0.36 blue:0.28 alpha:1.0] forState:UIControlStateNormal];
    backBtn.titleLabel.font = [UIFont systemFontOfSize:15.0 weight:UIFontWeightSemibold];
    [backBtn addTarget:self action:@selector(closeVillage) forControlEvents:UIControlEventTouchUpInside];
    [topBar addSubview:backBtn];

    UILabel *titleLabel = [[UILabel alloc] init];
    titleLabel.translatesAutoresizingMaskIntoConstraints = NO;
    titleLabel.text = @"3D 마을";
    titleLabel.textColor = [UIColor colorWithRed:0.15 green:0.19 blue:0.16 alpha:1.0];
    titleLabel.font = [UIFont systemFontOfSize:15.5 weight:UIFontWeightBold];
    [topBar addSubview:titleLabel];

    UIButton *reloadBtn = [UIButton buttonWithType:UIButtonTypeSystem];
    reloadBtn.translatesAutoresizingMaskIntoConstraints = NO;
    [reloadBtn setTitle:@"새로고침" forState:UIControlStateNormal];
    [reloadBtn setTitleColor:[UIColor colorWithRed:0.35 green:0.40 blue:0.37 alpha:1.0] forState:UIControlStateNormal];
    reloadBtn.titleLabel.font = [UIFont systemFontOfSize:14.0 weight:UIFontWeightMedium];
    [reloadBtn addTarget:self action:@selector(reloadVillage) forControlEvents:UIControlEventTouchUpInside];
    [topBar addSubview:reloadBtn];

    // WKWebView
    WKWebViewConfiguration *config = [[WKWebViewConfiguration alloc] init];
    config.allowsInlineMediaPlayback = YES;
    config.defaultWebpagePreferences.allowsContentJavaScript = YES;

    WKWebView *webView = [[WKWebView alloc] initWithFrame:CGRectZero configuration:config];
    webView.translatesAutoresizingMaskIntoConstraints = NO;
    webView.navigationDelegate = self;
    webView.opaque = NO;
    webView.backgroundColor = [UIColor colorWithRed:0.78 green:0.90 blue:0.84 alpha:1.0];
    webView.scrollView.bounces = NO;
    [container addSubview:webView];

    // Loading indicator
    UIActivityIndicatorView *spinner =
        [[UIActivityIndicatorView alloc] initWithActivityIndicatorStyle:UIActivityIndicatorViewStyleLarge];
    spinner.translatesAutoresizingMaskIntoConstraints = NO;
    spinner.hidesWhenStopped = YES;
    [container addSubview:spinner];

    // Error state panel
    UIView *errorContainer = [[UIView alloc] init];
    errorContainer.translatesAutoresizingMaskIntoConstraints = NO;
    errorContainer.backgroundColor = [UIColor colorWithRed:0.97 green:0.96 blue:0.93 alpha:0.98];
    errorContainer.hidden = YES;
    [container addSubview:errorContainer];

    UILabel *errorLabel = [[UILabel alloc] init];
    errorLabel.translatesAutoresizingMaskIntoConstraints = NO;
    errorLabel.numberOfLines = 0;
    errorLabel.textAlignment = NSTextAlignmentCenter;
    errorLabel.textColor = [UIColor colorWithRed:0.22 green:0.25 blue:0.23 alpha:1.0];
    errorLabel.font = [UIFont systemFontOfSize:14.5 weight:UIFontWeightRegular];
    [errorContainer addSubview:errorLabel];

    UIButton *retryBtn = [UIButton buttonWithType:UIButtonTypeSystem];
    retryBtn.translatesAutoresizingMaskIntoConstraints = NO;
    [retryBtn setTitle:@"다시 연결" forState:UIControlStateNormal];
    [retryBtn setTitleColor:UIColor.whiteColor forState:UIControlStateNormal];
    retryBtn.titleLabel.font = [UIFont systemFontOfSize:15.0 weight:UIFontWeightSemibold];
    retryBtn.backgroundColor = [UIColor colorWithRed:0.18 green:0.39 blue:0.31 alpha:1.0];
    retryBtn.layer.cornerRadius = 10.0;
    [retryBtn addTarget:self action:@selector(reloadVillage) forControlEvents:UIControlEventTouchUpInside];
    [errorContainer addSubview:retryBtn];

    [NSLayoutConstraint activateConstraints:@[
        [topBar.topAnchor constraintEqualToAnchor:container.topAnchor],
        [topBar.leadingAnchor constraintEqualToAnchor:container.leadingAnchor],
        [topBar.trailingAnchor constraintEqualToAnchor:container.trailingAnchor],
        [topBar.bottomAnchor constraintEqualToAnchor:container.safeAreaLayoutGuide.topAnchor constant:46.0],

        [divider.leadingAnchor constraintEqualToAnchor:topBar.leadingAnchor],
        [divider.trailingAnchor constraintEqualToAnchor:topBar.trailingAnchor],
        [divider.bottomAnchor constraintEqualToAnchor:topBar.bottomAnchor],
        [divider.heightAnchor constraintEqualToConstant:0.5],

        [backBtn.leadingAnchor constraintEqualToAnchor:topBar.leadingAnchor constant:14.0],
        [backBtn.bottomAnchor constraintEqualToAnchor:topBar.bottomAnchor constant:-8.0],

        [titleLabel.centerXAnchor constraintEqualToAnchor:topBar.centerXAnchor],
        [titleLabel.centerYAnchor constraintEqualToAnchor:backBtn.centerYAnchor],

        [reloadBtn.trailingAnchor constraintEqualToAnchor:topBar.trailingAnchor constant:-14.0],
        [reloadBtn.centerYAnchor constraintEqualToAnchor:backBtn.centerYAnchor],

        [webView.topAnchor constraintEqualToAnchor:topBar.bottomAnchor],
        [webView.leadingAnchor constraintEqualToAnchor:container.leadingAnchor],
        [webView.trailingAnchor constraintEqualToAnchor:container.trailingAnchor],
        [webView.bottomAnchor constraintEqualToAnchor:container.bottomAnchor],

        [spinner.centerXAnchor constraintEqualToAnchor:webView.centerXAnchor],
        [spinner.centerYAnchor constraintEqualToAnchor:webView.centerYAnchor],

        [errorContainer.topAnchor constraintEqualToAnchor:topBar.bottomAnchor],
        [errorContainer.leadingAnchor constraintEqualToAnchor:container.leadingAnchor],
        [errorContainer.trailingAnchor constraintEqualToAnchor:container.trailingAnchor],
        [errorContainer.bottomAnchor constraintEqualToAnchor:container.bottomAnchor],

        [errorLabel.leadingAnchor constraintEqualToAnchor:errorContainer.leadingAnchor constant:28.0],
        [errorLabel.trailingAnchor constraintEqualToAnchor:errorContainer.trailingAnchor constant:-28.0],
        [errorLabel.centerYAnchor constraintEqualToAnchor:errorContainer.centerYAnchor constant:-28.0],

        [retryBtn.topAnchor constraintEqualToAnchor:errorLabel.bottomAnchor constant:18.0],
        [retryBtn.centerXAnchor constraintEqualToAnchor:errorContainer.centerXAnchor],
        [retryBtn.widthAnchor constraintEqualToConstant:124.0],
        [retryBtn.heightAnchor constraintEqualToConstant:40.0],
    ]];

    [window addSubview:container];
    self.overlayContainer = container;
    self.webView = webView;
    self.spinner = spinner;
    self.errorContainer = errorContainer;
    self.errorLabel = errorLabel;
}

- (void)openVillage {
    if (!self.overlayContainer || !self.attachedWindow) {
        return;
    }
    [self.attachedWindow bringSubviewToFront:self.overlayContainer];
    self.overlayContainer.hidden = NO;
    self.floatingButton.hidden = YES;

    if (!self.hasLoadedOnce) {
        self.hasLoadedOnce = YES;
        [self loadTargetURL];
    }

    [UIView animateWithDuration:0.20 animations:^{
        self.overlayContainer.alpha = 1.0;
    }];
}

- (void)closeVillage {
    if (!self.overlayContainer) {
        return;
    }
    [self.overlayContainer endEditing:YES];
    [UIView animateWithDuration:0.18 animations:^{
        self.overlayContainer.alpha = 0.0;
    } completion:^(__unused BOOL finished) {
        self.overlayContainer.hidden = YES;
        self.floatingButton.hidden = NO;
        if (self.attachedWindow && self.floatingButton) {
            [self.attachedWindow bringSubviewToFront:self.floatingButton];
        }
    }];
}

- (void)loadTargetURL {
    if (!self.targetURL || !self.webView) {
        return;
    }
    self.errorContainer.hidden = YES;
    [self.spinner startAnimating];
    NSURLRequest *req = [NSURLRequest requestWithURL:self.targetURL
                                         cachePolicy:NSURLRequestReloadIgnoringLocalCacheData
                                     timeoutInterval:15.0];
    [self.webView loadRequest:req];
}

- (void)reloadVillage {
    [self loadTargetURL];
}

- (void)webView:(__unused WKWebView *)webView didFinishNavigation:(__unused WKNavigation *)navigation {
    [self.spinner stopAnimating];
    self.errorContainer.hidden = YES;
}

- (void)showLoadError:(NSError *)error {
    [self.spinner stopAnimating];
    NSString *urlText = self.targetURL.absoluteString ?: @"";
    self.errorLabel.text = [NSString stringWithFormat:
        @"3D 마을 서버에 연결할 수 없어요.\n\n%@\n\n맥에서 아래 명령으로 pao-host가 켜져 있는지 확인해 주세요:\nPAO_ADDR=0.0.0.0:7878 ./target/release/pao-host\n\n(%@)",
        urlText,
        error.localizedDescription ?: @"연결 실패"];
    self.errorContainer.hidden = NO;
}

- (void)webView:(__unused WKWebView *)webView
    didFailProvisionalNavigation:(__unused WKNavigation *)navigation
                       withError:(NSError *)error {
    if (error.code == NSURLErrorCancelled) {
        return;
    }
    [self showLoadError:error];
}

- (void)webView:(__unused WKWebView *)webView
              didFailNavigation:(__unused WKNavigation *)navigation
                      withError:(NSError *)error {
    if (error.code == NSURLErrorCancelled) {
        return;
    }
    [self showLoadError:error];
}

@end

void pao_install_village_overlay(const char *url_utf8) {
    if (!url_utf8 || url_utf8[0] == '\0') {
        return;
    }
    NSString *urlString = [NSString stringWithUTF8String:url_utf8];
    if (!urlString || urlString.length == 0) {
        return;
    }
    dispatch_async(dispatch_get_main_queue(), ^{
        [[PAOVillageOverlayManager shared] installWithURLString:urlString];
    });
}
