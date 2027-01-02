// Called only by the updater's blocking worker. The running code is the pin.
// No grant, path, certificate name or signing command comes from the renderer.
#import <Foundation/Foundation.h>
#import <Security/Security.h>
#import <CommonCrypto/CommonDigest.h>
#import <signal.h>

static NSString *const AppID = @"com.mesh-talk.desktop";
static NSString *const TileID = @"com.mesh-talk.desktop.tile";
static NSString *const TilePath = @"Contents/PlugIns/MeshTalkTile.docktileplugin";
static NSString *const LocalSigner = @"Mesh Talk Local Signer";
static NSString *const Codesign = @"/usr/bin/codesign";
static NSString *const Security = @"/usr/bin/security";

// These operations and states correspond to permission_signing.rs.
enum { InstallUpdate, EnableSigning, RemoveSigning };
enum { Unavailable, AdHoc, Enabled, NeedsAttention, Invalid };

static NSString *loginKeychain(void) {
    return [NSHomeDirectory() stringByAppendingPathComponent:@"Library/Keychains/login.keychain-db"];
}

// No shell, inherited input, diagnostics, arbitrary tool paths or unbounded waits.
// Only openssl emits data, a single 2048-bit key which stays in an anonymous pipe.
static BOOL runTool(NSString *path, NSArray *args, NSPipe *output) {
    NSTask *task = [NSTask new];
    task.launchPath = path;
    task.arguments = args;
    task.environment = @{@"PATH":@"/usr/bin:/bin", @"HOME":NSHomeDirectory()};
    task.standardInput = task.standardError = NSFileHandle.fileHandleWithNullDevice;
    task.standardOutput = output ?: NSFileHandle.fileHandleWithNullDevice;
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    task.terminationHandler = ^(__unused NSTask *finished) { dispatch_semaphore_signal(done); };
    if (![task launchAndReturnError:NULL]) return NO;
    if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 120*NSEC_PER_SEC))) {
        if (task.running) kill(task.processIdentifier, SIGKILL);
        [task waitUntilExit];
        return NO;
    }
    return task.terminationReason == NSTaskTerminationReasonExit && task.terminationStatus == 0;
}

static NSDictionary *information(SecStaticCodeRef code) {
    CFDictionaryRef result = NULL;
    if (!code || SecCodeCopySigningInformation(code, kSecCSSigningInformation, &result)) return nil;
    return CFBridgingRelease(result);
}

static id staticCode(NSString *path) {
    SecStaticCodeRef code = NULL;
    if (SecStaticCodeCreateWithPath((__bridge CFURLRef)[NSURL fileURLWithPath:path], 0, &code)) return nil;
    return CFBridgingRelease(code);
}

static NSDictionary *runningInfo(void) {
    SecCodeRef code = NULL;
    if (SecCodeCopySelf(0, &code)) return nil;
    NSDictionary *info = information((SecStaticCodeRef)code);
    CFRelease(code);
    return info;
}

static NSData *leaf(NSDictionary *info) {
    id first = [info[(__bridge id)kSecCodeInfoCertificates] firstObject];
    return first ? CFBridgingRelease(SecCertificateCopyData((__bridge SecCertificateRef)first)) : nil;
}

static BOOL isAdHoc(NSDictionary *info) {
    return ([info[(__bridge id)kSecCodeInfoFlags] unsignedIntValue] & kSecCodeSignatureAdhoc) != 0;
}

static BOOL isLocal(NSDictionary *info) {
    NSArray *chain = info[(__bridge id)kSecCodeInfoCertificates];
    if (chain.count != 1) return NO;
    SecCertificateRef cert = (__bridge SecCertificateRef)chain.firstObject;
    NSString *subject = CFBridgingRelease(SecCertificateCopySubjectSummary(cert));
    return [subject isEqual:LocalSigner] &&
        [CFBridgingRelease(SecCertificateCopyNormalizedIssuerSequence(cert))
            isEqual:CFBridgingRelease(SecCertificateCopyNormalizedSubjectSequence(cert))];
}

// This is the selector accepted by codesign. Trust checks below compare the
// entire certificate. Deletion uses security's SHA-256 selector.
static NSString *fingerprint(NSData *der, BOOL selector) {
    unsigned char digest[CC_SHA256_DIGEST_LENGTH];
    if (selector) CC_SHA1(der.bytes, (CC_LONG)der.length, digest);
    else CC_SHA256(der.bytes, (CC_LONG)der.length, digest);
    NSMutableString *hex = [NSMutableString string];
    for (int i=0; i<(selector ? CC_SHA1_DIGEST_LENGTH : CC_SHA256_DIGEST_LENGTH); ++i)
        [hex appendFormat:@"%02X", digest[i]];
    return hex;
}

// File-based Keychain APIs are needed for /usr/bin/codesign's ACL and search
// domain. Never ask for access to a key during a read-only Settings visit.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
static OSStatus identityStatus(NSData *der, NSString *keychain) {
    SecKeychainRef store = NULL;
    OSStatus status = SecKeychainOpen(keychain.fileSystemRepresentation, &store);
    if (status) return status;
    SecKeychainStatus flags = 0;
    status = SecKeychainGetStatus(store, &flags);
    if (!status && !(flags & kSecUnlockStateStatus)) status = errSecInteractionNotAllowed;
    if (!status) {
        SecCertificateRef cert = SecCertificateCreateWithData(NULL, (__bridge CFDataRef)der);
        SecIdentityRef identity = NULL;
        status = cert ? SecIdentityCreateWithCertificate(store, cert, &identity) : errSecParam;
        if (identity) CFRelease(identity);
        if (cert) CFRelease(cert);
    }
    CFRelease(store);
    return status;
}

static BOOL importIdentity(NSData *privateKey, NSData *der, NSString *keychain) {
    SecKeychainRef store = NULL;
    if (SecKeychainOpen(keychain.fileSystemRepresentation, &store)) return NO;
    SecTrustedApplicationRef tool = NULL;
    SecAccessRef access = NULL;
    SecCertificateRef cert = SecCertificateCreateWithData(NULL, (__bridge CFDataRef)der);
    BOOL success = NO;
    if (cert && !SecTrustedApplicationCreateFromPath(Codesign.fileSystemRepresentation, &tool) &&
        !SecAccessCreate((__bridge CFStringRef)LocalSigner, (__bridge CFArrayRef)@[(__bridge id)tool], &access)) {
        SecItemImportExportKeyParameters params = {0};
        params.version = SEC_KEY_IMPORT_EXPORT_PARAMS_VERSION;
        params.accessRef = access;
        params.flags = kSecKeyImportOnlyOne;
        params.keyUsage = CFBridgingRetain(@[(__bridge id)kSecAttrCanSign]);
        params.keyAttributes = CFBridgingRetain(@[(__bridge id)kSecAttrIsPermanent, (__bridge id)kSecAttrIsSensitive]);
        SecExternalFormat format = kSecFormatUnknown;
        SecExternalItemType type = kSecItemTypePrivateKey;
        if (!SecCertificateAddToKeychain(cert, store)) {
            success = !SecItemImport((__bridge CFDataRef)privateKey, NULL, &format, &type, 0, &params, store, NULL);
            if (!success) SecKeychainItemDelete((SecKeychainItemRef)cert);
        }
        CFRelease(params.keyUsage);
        CFRelease(params.keyAttributes);
    }
    if (cert) CFRelease(cert);
    if (access) CFRelease(access);
    if (tool) CFRelease(tool);
    CFRelease(store);
    return success;
}
#pragma clang diagnostic pop

static BOOL removeIdentity(NSData *der) {
    if (!der) return NO;
    NSString *hash = fingerprint(der, NO);
    NSString *store = loginKeychain();
    OSStatus status = identityStatus(der, store);
    if (status && status != errSecItemNotFound) return NO;
    // Trust settings can outlive a certificate removed in Keychain Access.
    // Revoke by exact certificate data even when there is no key left.
    SecCertificateRef cert = SecCertificateCreateWithData(NULL, (__bridge CFDataRef)der);
    if (!cert) return NO;
    CFArrayRef settings = NULL;
    OSStatus trusted = SecTrustSettingsCopyTrustSettings(cert, kSecTrustSettingsDomainUser, &settings);
    if (settings) CFRelease(settings);
    if (!trusted) trusted = SecTrustSettingsRemoveTrustSettings(cert, kSecTrustSettingsDomainUser);
    CFRelease(cert);
    if (trusted && trusted != errSecItemNotFound) return NO;
    if (!status)
        return runTool(Security, @[@"delete-identity", @"-Z", hash, store], nil);
    // A user may have removed just the private key or the entire identity.
    return runTool(Security, @[@"delete-certificate", @"-Z", hash, store], nil);
}

static BOOL trustForSigning(NSData *der) {
    SecCertificateRef cert = SecCertificateCreateWithData(NULL, (__bridge CFDataRef)der);
    SecPolicyRef policy = SecPolicyCreateWithProperties(kSecPolicyAppleCodeSigning, NULL);
    BOOL allowed = NO;
    if (cert && policy) {
        NSDictionary *scope = @{
            (__bridge id)kSecTrustSettingsPolicy: (__bridge id)policy,
            (__bridge id)kSecTrustSettingsResult: @(kSecTrustSettingsResultTrustRoot)
        };
        allowed = !SecTrustSettingsSetTrustSettings(cert, kSecTrustSettingsDomainUser, (__bridge CFDictionaryRef)scope);
    }
    if (policy) CFRelease(policy);
    if (cert) CFRelease(cert);
    return allowed;
}

static NSData *generateCertificate(NSString *directory, NSData **privateKey) {
    NSString *config = [directory stringByAppendingPathComponent:@"signer.cnf"];
    NSString *cert = [directory stringByAppendingPathComponent:@"signer.der"];
    NSString *settings = [NSString stringWithFormat:
        @"[req]\nprompt=no\ndistinguished_name=subject\nx509_extensions=signing\n"
        @"[subject]\nCN=%@\n[signing]\nbasicConstraints=critical,CA:FALSE\n"
        @"keyUsage=critical,digitalSignature\nextendedKeyUsage=critical,codeSigning\nsubjectKeyIdentifier=hash\n",
        LocalSigner];
    if (![settings writeToFile:config atomically:YES encoding:NSUTF8StringEncoding error:NULL]) return nil;
    NSPipe *pipe = [NSPipe pipe];
    if (!runTool(@"/usr/bin/openssl", @[@"req", @"-x509", @"-newkey", @"rsa:2048", @"-sha256",
        @"-nodes", @"-days", @"3650", @"-config", config, @"-outform", @"DER", @"-out", cert,
        @"-keyout", @"/dev/stdout"], pipe)) return nil;
    *privateKey = [pipe.fileHandleForReading readDataToEndOfFile];
    return [NSData dataWithContentsOfFile:cert];
}

static NSData *createIdentity(NSString *directory, void **cleanup) {
    NSString *store = loginKeychain();
    NSData *der;
    @autoreleasepool {
        NSData *key = nil;
        der = generateCertificate(directory, &key);
        if (!key.length || !der.length || !importIdentity(key, der, store)) return nil;
    }
    *cleanup = (void *)CFBridgingRetain(der);
    if (identityStatus(der, store) || !trustForSigning(der)) return nil;
    return der;
}

static BOOL trustedForSigning(NSData *der) {
    SecCertificateRef cert = SecCertificateCreateWithData(NULL, (__bridge CFDataRef)der);
    SecPolicyRef policy = SecPolicyCreateWithProperties(kSecPolicyAppleCodeSigning, NULL);
    SecTrustRef trust = NULL;
    BOOL valid = NO;
    if (cert && policy && !SecTrustCreateWithCertificates(cert, policy, &trust)) {
        SecTrustSetNetworkFetchAllowed(trust, false);
        if (@available(macOS 10.14, *)) {
            valid = SecTrustEvaluateWithError(trust, NULL);
        }
#if __MAC_OS_X_VERSION_MIN_REQUIRED < 101400
        else {
            SecTrustResultType result = kSecTrustResultInvalid;
            valid = !SecTrustEvaluate(trust, &result) &&
                (result == kSecTrustResultProceed || result == kSecTrustResultUnspecified);
        }
#endif
        CFRelease(trust);
    }
    if (policy) CFRelease(policy);
    if (cert) CFRelease(cert);
    return valid;
}

int mesh_permission_signing_state(void) {
    @autoreleasepool {
        if (![NSBundle.mainBundle.bundleIdentifier isEqual:AppID]) return Unavailable;
        NSDictionary *info = runningInfo();
        if (![info[(__bridge id)kSecCodeInfoIdentifier] isEqual:AppID]) return Invalid;
        if (isAdHoc(info)) return AdHoc;
        if (!isLocal(info)) return Invalid;
        NSData *der = leaf(info);
        return !identityStatus(der, loginKeychain()) && trustedForSigning(der) ? Enabled : NeedsAttention;
    }
}

static const SecCSFlags Strict = kSecCSStrictValidate | kSecCSCheckAllArchitectures | kSecCSCheckNestedCode;
static BOOL sameCode(NSDictionary *a, NSDictionary *b) {
    return [a[(__bridge id)kSecCodeInfoUnique] isEqual:b[(__bridge id)kSecCodeInfoUnique]];
}

static BOOL accepts(SecStaticCodeRef old, SecStaticCodeRef candidate) {
    SecRequirementRef requirement = NULL;
    if (SecCodeCopyDesignatedRequirement(old, 0, &requirement)) return NO;
    BOOL valid = !SecStaticCodeCheckValidity(candidate, Strict, requirement);
    CFRelease(requirement);
    return valid;
}

static BOOL signCode(NSString *path, NSString *identifier, NSData *der) {
    NSMutableArray *args = [@[@"--force", @"--timestamp=none", @"--identifier", identifier] mutableCopy];
    if (der) [args addObjectsFromArray:@[@"--keychain", loginKeychain()]];
    if ([identifier isEqual:AppID])
        [args addObjectsFromArray:@[@"--options", @"runtime", @"--preserve-metadata=entitlements"]];
    [args addObjectsFromArray:@[@"--sign", der ? fingerprint(der, YES) : @"-", path]];
    return runTool(Codesign, args, nil);
}

static BOOL matchesSigner(NSDictionary *info, NSData *der) {
    return der ? (isLocal(info) && [der isEqual:leaf(info)]) : isAdHoc(info);
}

static BOOL matchesBundle(NSDictionary *info, NSString *identifier, NSString *executable) {
    NSDictionary *plist = info[(__bridge id)kSecCodeInfoPList];
    NSURL *url = info[(__bridge id)kSecCodeInfoMainExecutable];
    if (!url.isFileURL || ![url.URLByResolvingSymlinksInPath isEqual:url.URLByStandardizingPath]) return NO;
    NSArray *architectures = CFBridgingRelease(CFBundleCopyExecutableArchitecturesForURL((__bridge CFURLRef)url));
#if defined(__arm64__)
    if (@available(macOS 11.0, *)) {
        if (![architectures containsObject:@(kCFBundleExecutableArchitectureARM64)]) return NO;
    } else return NO;
#else
    if (![architectures containsObject:@(kCFBundleExecutableArchitectureX86_64)]) return NO;
#endif
    return [info[(__bridge id)kSecCodeInfoIdentifier] isEqual:identifier] &&
        [plist[@"CFBundleIdentifier"] isEqual:identifier] &&
        [plist[@"CFBundleExecutable"] isEqual:executable] && [url.lastPathComponent isEqual:executable];
}

// Validate the complete bundle before and after signing. Only the known dock
// tile is nested code. Preserve the release's entitlements and hardened runtime.
static BOOL validBundle(NSString *bundle, NSDictionary *entitlements, NSData *der) {
    NSString *tile = [bundle stringByAppendingPathComponent:TilePath];
    id appCode = staticCode(bundle), tileCode = staticCode(tile);
    NSDictionary *app = information((__bridge SecStaticCodeRef)appCode);
    NSDictionary *plugin = information((__bridge SecStaticCodeRef)tileCode);
    return matchesBundle(app, AppID, @"mesh-talk") && matchesBundle(plugin, TileID, @"MeshTalkTile") &&
        matchesSigner(app, der) && matchesSigner(plugin, der) &&
        ([app[(__bridge id)kSecCodeInfoFlags] unsignedIntValue] & kSecCodeSignatureRuntime) &&
        [app[(__bridge id)kSecCodeInfoEntitlementsDict] isEqual:entitlements] &&
        ![plugin[(__bridge id)kSecCodeInfoEntitlementsDict] count] &&
        !SecStaticCodeCheckValidity((__bridge SecStaticCodeRef)appCode, Strict, NULL) &&
        !SecStaticCodeCheckValidity((__bridge SecStaticCodeRef)tileCode, Strict, NULL);
}

// The caller owns the returned certificate until the atomic swap is settled.
// A failed enable removes only the newly created identity. A successful disable
// removes only the certificate that was embedded in the previous running app.
bool mesh_prepare_permission_signature(const char *destination, int operation, void **cleanup) {
    @autoreleasepool {
        NSString *path = @(destination);
        NSString *current = NSBundle.mainBundle.bundlePath;
        NSDictionary *running = runningInfo();
        NSDictionary *rights = running[(__bridge id)kSecCodeInfoEntitlementsDict];
        NSData *existing = leaf(running);
        int state = mesh_permission_signing_state();
        if (!((operation == EnableSigning && state == AdHoc) ||
              (operation == RemoveSigning && (state == Enabled || state == NeedsAttention)) ||
              (operation == InstallUpdate && state == Enabled))) return false;
        if (!validBundle(current, rights, existing)) return false;
        if (operation != InstallUpdate &&
            ![NSFileManager.defaultManager copyItemAtPath:current toPath:path error:NULL]) return false;
        if (!validBundle(path, rights, operation == RemoveSigning ? existing : nil)) return false;
        if (operation != InstallUpdate && !sameCode(running, information((__bridge SecStaticCodeRef)staticCode(path))))
            return false;
        NSData *signer = existing;
        if (operation == EnableSigning) {
            signer = createIdentity(path.stringByDeletingLastPathComponent, cleanup);
            if (!signer || !trustedForSigning(signer)) return false;
        } else if (operation == RemoveSigning) {
            *cleanup = (void *)CFBridgingRetain(existing);
            signer = nil;
        }
        if (!signCode([path stringByAppendingPathComponent:TilePath], TileID, signer) ||
            !signCode(path, AppID, signer) || !validBundle(path, rights, signer)) return false;
        id old = staticCode(current), candidate = staticCode(path);
        if (!sameCode(running, information((__bridge SecStaticCodeRef)old))) return false;
        return operation != InstallUpdate ||
            (accepts((__bridge SecStaticCodeRef)old, (__bridge SecStaticCodeRef)candidate) &&
             accepts((__bridge SecStaticCodeRef)candidate, (__bridge SecStaticCodeRef)old));
    }
}

bool mesh_finish_permission_signature(void *cleanup, bool remove) {
    @autoreleasepool {
        NSData *certificate = CFBridgingRelease(cleanup);
        return !remove || !certificate || removeIdentity(certificate);
    }
}
