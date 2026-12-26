// Only the scope identifier is searchable. The login, endpoint binding and
// automatic-sync consent live together in the generic password data.
#import <Foundation/Foundation.h>
#import <Security/Security.h>

static NSMutableDictionary *query(const char *slot) {
    return [@{
        (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService: @"io.github.jfmyers9.sinopia.koreader.v1",
        (__bridge id)kSecAttrAccount: @(slot),
        (__bridge id)kSecAttrSynchronizable: @NO
    } mutableCopy];
}

bool sinopia_keychain_id(uint8_t *output) {
    return SecRandomCopyBytes(kSecRandomDefault, 16, output) == errSecSuccess;
}

bool sinopia_keychain_read(const char *slot, uint8_t *output, size_t *length) {
    @autoreleasepool {
        NSMutableDictionary *request = query(slot);
        request[(__bridge id)kSecReturnData] = @YES;
        request[(__bridge id)kSecMatchLimit] = (__bridge id)kSecMatchLimitOne;
        CFTypeRef result = NULL;
        OSStatus status = SecItemCopyMatching((__bridge CFDictionaryRef)request, &result);
        NSData *data = CFBridgingRelease(result);
        if (status != errSecSuccess || ![data isKindOfClass:NSData.class] ||
            data.length == 0 || data.length > *length) return false;
        [data getBytes:output length:data.length];
        *length = data.length;
        return true;
    }
}

bool sinopia_keychain_save(const char *slot, const uint8_t *input, size_t length, bool update) {
    @autoreleasepool {
        NSMutableDictionary *request = query(slot);
        NSData *data = [NSData dataWithBytes:input length:length];
        NSDictionary *fields = @{(__bridge id)kSecValueData: data};
        if (update) {
            return SecItemUpdate((__bridge CFDictionaryRef)request,
                                 (__bridge CFDictionaryRef)fields) == errSecSuccess;
        }
        request[(__bridge id)kSecAttrLabel] = @"Sinopia KOReader Sync";
        [request addEntriesFromDictionary:fields];
        return SecItemAdd((__bridge CFDictionaryRef)request, NULL) == errSecSuccess;
    }
}

bool sinopia_keychain_delete(const char *slot) {
    @autoreleasepool {
        OSStatus status = SecItemDelete((__bridge CFDictionaryRef)query(slot));
        return status == errSecSuccess || status == errSecItemNotFound;
    }
}
