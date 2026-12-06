#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

@interface NSPasteboard (Panel)
- (NSArray *)getFilePaths;
@end

/// PanelHostView is the Content view of a Panel window.
// It is backed by a Metal CALayer.
@interface PanelHostView : NSView <CALayerDelegate, NSTextInputClient>
- (PanelHostView *)initWithFrame:(NSRect)frame
                    metalDevice:(id)metalDevice
             enableTitlebarDrag:(BOOL)enableTitlebarDrag
                       testMode:(BOOL)testMode;
- (void)setAsyncCallback:(BOOL)shouldAsync;
- (void)setPresentsWithTransaction:(BOOL)presentsWithTransaction;
- (BOOL)keyDownImpl:(NSEvent *)event;
@end
