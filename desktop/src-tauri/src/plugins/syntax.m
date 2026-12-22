#import <JavaScriptCore/JavaScriptCore.h>

int plugin_check_module(const char *parser, size_t parserLength, const char *source,
                        size_t length, int *line, int *column) {
    @autoreleasepool {
        JSContext *context = [[JSContext alloc] init];
        NSString *script = [[NSString alloc] initWithBytes:parser length:parserLength encoding:NSUTF8StringEncoding];
        NSString *text = [[NSString alloc] initWithBytes:source length:length encoding:NSUTF8StringEncoding];
        if (!context || !script || !text) return 4;
        [context evaluateScript:script];
        if (context.exception) return 4;
        JSValue *result = [context[@"validatePlugin"] callWithArguments:@[text]];
        if (context.exception || !result.isArray) return 4;
        *line = [result[1] toInt32];
        *column = [result[2] toInt32];
        return [result[0] toInt32];
    }
}
