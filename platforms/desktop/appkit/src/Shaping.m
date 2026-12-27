// CoreText chooses system fallback faces and applies script-specific shaping.
// Use the exact same transform for glyphs and carets. All data is borrowed
// synchronously, including for exports before the application is initialized.
#import <CoreText/CoreText.h>
#import <Foundation/Foundation.h>

bool sinopia_shape(const uint8_t *bytes, size_t length, size_t width, size_t height,
                   bool bold, bool italic, uint8_t *mask, float *carets, size_t count) {
    @autoreleasepool {
        NSString *text = [[NSString alloc] initWithBytes:bytes length:length
                                               encoding:NSUTF8StringEncoding];
        if (!text || text.length + 1 != count) return false;
        CTFontRef font = CTFontCreateUIFontForLanguage(kCTFontUIFontSystem, height * 0.80, NULL);
        if (!font) return false;
        CTFontSymbolicTraits traits = (bold ? kCTFontBoldTrait : 0) | (italic ? kCTFontItalicTrait : 0);
        if (traits) {
            CTFontRef styled = CTFontCreateCopyWithSymbolicTraits(font, 0, NULL, traits, traits);
            if (styled) {
                CFRelease(font);
                font = styled;
            }
        }
        NSDictionary *attributes = @{
            (__bridge NSString *)kCTFontAttributeName: (__bridge id)font,
            (__bridge NSString *)kCTForegroundColorFromContextAttributeName: @YES,
        };
        CFRelease(font);
        NSAttributedString *string = [[NSAttributedString alloc] initWithString:text attributes:attributes];
        CTLineRef line = CTLineCreateWithAttributedString((__bridge CFAttributedStringRef)string);
        if (!line) return false;
        CGFloat ascent = 0, descent = 0;
        double advance = CTLineGetTypographicBounds(line, &ascent, &descent, NULL);
        if (!(advance > 0 && ascent + descent > 0)) {
            CFRelease(line);
            return false;
        }
        CGFloat sy = MIN(1, height / (ascent + descent));
        CGFloat sx = MIN(sy * 1.15, width / advance);
        CGFloat left = (width - advance * sx) / 2;
        CGFloat bottom = (height - (ascent + descent) * sy) / 2 + descent * sy;
        for (size_t i=0; i<count; ++i) {
            carets[i] = left + sx * CTLineGetOffsetForStringIndex(line, (CFIndex)i, NULL);
        }
        if (mask) {
            CGColorSpaceRef gray = CGColorSpaceCreateDeviceGray();
            if (!gray) {
                CFRelease(line);
                return false;
            }
            CGContextRef context = CGBitmapContextCreate(mask, width, height, 8, width, gray,
                                                         (CGBitmapInfo)kCGImageAlphaNone);
            CGColorSpaceRelease(gray);
            if (!context) {
                CFRelease(line);
                return false;
            }
            CGContextSetShouldSmoothFonts(context, false);
            CGContextSetGrayFillColor(context, 1, 1);
            CGContextTranslateCTM(context, left, bottom);
            CGContextScaleCTM(context, sx, sy);
            CTLineDraw(line, context);
            CGContextRelease(context);
        }
        CFRelease(line);
        return true;
    }
}
