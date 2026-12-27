#import <Foundation/Foundation.h>
#import <Vision/Vision.h>
#include <stdlib.h>
#include <string.h>

// Runs Apple's built-in on-device Vision OCR (`VNRecognizeTextRequest`) on a local image file.
// Returns a malloc'd UTF-8 string (free with `clipmind_ocr_free`), or NULL if no text is found.
char *clipmind_ocr_recognize_file(const char *utf8_path) {
    if (utf8_path == NULL) {
        return NULL;
    }

    @autoreleasepool {
        NSString *path = [NSString stringWithUTF8String:utf8_path];
        if (path == nil || path.length == 0) {
            return NULL;
        }
        NSURL *url = [NSURL fileURLWithPath:path];

        VNRecognizeTextRequest *request = [[VNRecognizeTextRequest alloc] init];
        request.recognitionLevel = VNRequestTextRecognitionLevelAccurate;
        request.usesLanguageCorrection = YES;

        NSError *error = nil;
        VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithURL:url options:@{}];
        BOOL ok = [handler performRequests:@[request] error:&error];
        if (!ok || error != nil) {
            return NULL;
        }

        NSArray<VNRecognizedTextObservation *> *results = request.results;
        if (results == nil || results.count == 0) {
            return NULL;
        }

        NSMutableArray<NSString *> *lines = [NSMutableArray arrayWithCapacity:results.count];
        for (VNRecognizedTextObservation *obs in results) {
            NSArray<VNRecognizedText *> *candidates = [obs topCandidates:1];
            if (candidates.count > 0 && candidates[0].string.length > 0) {
                [lines addObject:candidates[0].string];
            }
        }

        if (lines.count == 0) {
            return NULL;
        }

        NSString *joined = [lines componentsJoinedByString:@"\n"];
        const char *utf8 = [joined UTF8String];
        if (utf8 == NULL || utf8[0] == '\0') {
            return NULL;
        }
        return strdup(utf8);
    }
}

void clipmind_ocr_free(char *ptr) {
    if (ptr != NULL) {
        free(ptr);
    }
}
