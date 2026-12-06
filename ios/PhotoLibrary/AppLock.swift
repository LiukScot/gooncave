import CommonCrypto
import LocalAuthentication
import Security
import UIKit

// The app lock of Settings → Extra; see src-tauri/src/lock.rs. The code never leaves this file:
// the Keychain keeps a salted hash of it, on this device only.

private let keychainService = "app.gooncave.lock"
private let keychainAccount = "code"
private let failuresKey = "GoonCaveLockFailures"
/// Not secret: lets the cover know the lock is on when the Keychain cannot be read, as while the
/// phone locks.
private let enabledKey = "GoonCaveLockEnabled"
/// Whether Face ID unlocks; absent until the first `state` of a version with separate locks.
private let faceKey = "GoonCaveLockFaceID"
private let waitUntilKey = "GoonCaveLockWaitUntil"
/// Wrong codes allowed in a row before each further try waits.
private let freeTries = 5
/// The wait after each wrong code past the free ones, longer each time, then the last one each
/// time, like the iPhone's own lock screen.
private let waits: [TimeInterval] = [60, 5 * 60, 15 * 60, 60 * 60]

private func waitLength(after failures: Int) -> TimeInterval {
    failures < freeTries ? 0 : waits[min(failures - freeTries, waits.count - 1)]
}
/// The web page draws its lock screen once it is back on screen; until then the cover stays.
private let uncoverDelay: TimeInterval = 0.35
/// Turning the lock off or changing the code needs Face ID or the code this recently.
private let unlockValidity: TimeInterval = 120
private let hashRounds: UInt32 = 100_000

/// While GoonCave's own Face ID prompt is up, which must not bring the cover back: it would stay
/// for its delay after Face ID. Main queue only.
private var asking = false

/// When Face ID or the code last unlocked, and when Face ID last worked; main queue only.
private var unlockedAt: Date?
private var faceWorkedAt: Date?

private func recentlyUnlocked() -> Bool {
    unlockedAt.map { Date().timeIntervalSince($0) < unlockValidity } ?? false
}

/// Seconds on a clock the person cannot set: the iPhone's clock in Settings would let anyone
/// holding the unlocked phone skip a wait or the lock after time away. It goes on while the phone
/// sleeps and restarts at boot, which needs the iPhone's own passcode.
private func steadyNow() -> TimeInterval {
    TimeInterval(clock_gettime_nsec_np(CLOCK_MONOTONIC)) / 1_000_000_000
}

private func faceRecentlyWorked() -> Bool {
    faceWorkedAt.map { Date().timeIntervalSince($0) < unlockValidity } ?? false
}

private struct Stored: Codable {
    let salt: Data
    let hash: Data
}

/// PBKDF2: a short code must cost real time to guess even from a copy of the Keychain item.
private func digest(_ code: String, _ salt: Data) -> Data {
    var hash = Data(count: 32)
    let password = Array(code.utf8).map { CChar(bitPattern: $0) }
    let status = hash.withUnsafeMutableBytes { output in
        salt.withUnsafeBytes { saltBytes in
            CCKeyDerivationPBKDF(
                CCPBKDFAlgorithm(kCCPBKDF2), password, password.count,
                saltBytes.bindMemory(to: UInt8.self).baseAddress, salt.count,
                CCPseudoRandomAlgorithm(kCCPRFHmacAlgSHA256), hashRounds,
                output.bindMemory(to: UInt8.self).baseAddress, 32)
        }
    }
    // Empty on failure: `set` refuses to store it and `check` never matches it.
    return Int(status) == kCCSuccess ? hash : Data()
}

private func keychainQuery() -> [String: Any] {
    [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: keychainService,
        kSecAttrAccount as String: keychainAccount,
    ]
}

/// Whether the Keychain refuses to read the code because the phone is locked, as when iOS
/// launches the app in the background: a code then looks missing. Any other error must not refuse
/// Face ID, which may be the only lock.
private func keychainLocked() -> Bool {
    var query = keychainQuery()
    query[kSecReturnData as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    var item: CFTypeRef?
    return SecItemCopyMatching(query as CFDictionary, &item) == errSecInteractionNotAllowed
}

private func readStored() -> Stored? {
    var query = keychainQuery()
    query[kSecReturnData as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    var item: CFTypeRef?
    guard SecItemCopyMatching(query as CFDictionary, &item) == errSecSuccess, let data = item as? Data else {
        return nil
    }
    return try? JSONDecoder().decode(Stored.self, from: data)
}

private func writeStored(_ stored: Stored) -> OSStatus {
    SecItemDelete(keychainQuery() as CFDictionary)
    guard let data = try? JSONEncoder().encode(stored) else { return errSecParam }
    var item = keychainQuery()
    item[kSecValueData as String] = data
    // Not in backups and not on other devices: the lock belongs to this iPhone.
    item[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
    return SecItemAdd(item as CFDictionary, nil)
}

private func resetFailures() {
    UserDefaults.standard.removeObject(forKey: failuresKey)
    UserDefaults.standard.removeObject(forKey: waitUntilKey)
}

private func faceLock() -> Bool {
    UserDefaults.standard.bool(forKey: faceKey)
}

private func anyLock() -> Bool {
    faceLock() || readStored() != nil
}

/// What is left of the wait set after the last wrong code. After a reboot, or from a version that
/// saved the iPhone's clock, the saved end is further ahead than the wait itself: the wait then
/// starts over, once, and counts down from there.
private func remainingWait() -> Int {
    let now = steadyNow()
    let length = waitLength(after: UserDefaults.standard.integer(forKey: failuresKey))
    var until = UserDefaults.standard.double(forKey: waitUntilKey)
    if until - now > length {
        until = now + length
        UserDefaults.standard.set(until, forKey: waitUntilKey)
    }
    return max(0, Int((until - now).rounded(.up)))
}

/// The name the person knows, also while Face ID cannot be used.
private func biometryLabel() -> String {
    let context = LAContext()
    var error: NSError?
    _ = context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error)
    return context.biometryType == .touchID ? "Touch ID" : "Face ID"
}

private func biometry() -> String {
    let context = LAContext()
    var error: NSError?
    guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error) else { return "none" }
    switch context.biometryType {
    case .faceID: return "faceID"
    case .touchID: return "touchID"
    default: return "none"
    }
}

/// Covers the window while the app is not active, so the app switcher shows no content.
private final class Cover {
    static let shared = Cover()
    private var view: UIView?
    private var away = false
    private var returnedAt: Date?
    /// When the app last went to the background and came back, on `steadyNow`.
    private var leftAt: TimeInterval?
    private var backAt: TimeInterval?

    private init() {
        let center = NotificationCenter.default
        center.addObserver(forName: UIApplication.willResignActiveNotification, object: nil, queue: .main) { _ in
            if !asking { Cover.shared.show() }
        }
        // Leaving for the Home Screen during the prompt: the app switcher must still see nothing.
        center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { _ in
            Cover.shared.away = true
            Cover.shared.leftAt = steadyNow()
            Cover.shared.show()
        }
        center.addObserver(forName: UIApplication.willEnterForegroundNotification, object: nil, queue: .main) { _ in
            Cover.shared.away = false
            Cover.shared.returnedAt = Date()
            Cover.shared.backAt = steadyNow()
        }
        center.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main) { _ in
            DispatchQueue.main.asyncAfter(deadline: .now() + uncoverDelay) { Cover.shared.hide() }
        }
    }

    func show() {
        guard view == nil, UserDefaults.standard.bool(forKey: enabledKey) else { return }
        let window = UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .flatMap(\.windows)
            .first(where: \.isKeyWindow)
        guard let window else { return }
        let cover = UIView(frame: window.bounds)
        cover.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        cover.backgroundColor = .systemBackground
        window.addSubview(cover)
        view = cover
    }

    func hide() {
        // Back in the background before the delay ran out: keep covering.
        guard UIApplication.shared.applicationState == .active else { return }
        remove()
    }

    /// The page asks for Face ID once its lock screen is drawn, so the cover can go. `hide` cannot
    /// do it: the prompt keeps the app inactive until after Face ID. Returns what it found, for
    /// the log.
    func hideForPrompt() -> String {
        let state: String
        switch UIApplication.shared.applicationState {
        case .active: state = "active"
        case .inactive: state = "inactive"
        default: state = "in the background"
        }
        let covered = view != nil
        if !away { remove() }
        let since = returnedAt.map { "\(Int(Date().timeIntervalSince($0) * 1000)) ms after the last return" }
            ?? "with no return since launch"
        return "asked \(since), app \(state), cover \(!covered ? "absent" : away ? "kept" : "removed")"
    }

    /// Seconds the app spent in the background the last time, up to now while it still is. A
    /// finished stay is told once, so a later question without a new one is not answered with it.
    func awaySeconds() -> Int {
        guard let leftAt else { return 0 }
        guard let backAt, backAt >= leftAt else { return max(0, Int(steadyNow() - leftAt)) }
        self.leftAt = nil
        return max(0, Int(backAt - leftAt))
    }

    private func remove() {
        view?.removeFromSuperview()
        view = nil
    }
}

/// One entry point for the lock, so an older app finds it missing as a whole. `request` is
/// `{"action", "code"?}`:
/// - `state`: `{"code", "face", "biometry": "faceID" | "touchID" | "none", "wait"}`
/// - `set` with a code: `{"code": true}`
/// - `check` with a code: `{"ok", "wait"}`; `wait` counts the seconds before the next try
/// - `clear`: `{"code": false}`
/// - `faceOn`, `faceOff`: `{"face"}`
/// - `biometric`: `{"ok", "trace"}`, with `"fallback": true` when the person chose the code;
///   `trace` goes to the log
/// - `away`: `{"away"}`, the seconds the app last spent in the background
/// Changing a lock while one is on needs Face ID or the code in the last two minutes.
/// Any of them may answer `{"error"}`.
@_cdecl("gooncave_lock")
public func appLock(_ request: UnsafePointer<CChar>, _ done: Done, _ context: UnsafeMutableRawPointer?) {
    let fields = (try? JSONSerialization.jsonObject(with: Data(String(cString: request).utf8))) as? [String: Any] ?? [:]
    let code = fields["code"] as? String ?? ""
    DispatchQueue.main.async {
        _ = Cover.shared
        // Needs no Keychain: the page asks it on every return, also while the phone is locked.
        if fields["action"] as? String == "away" {
            return reply(done, context, ["away": Cover.shared.awaySeconds()])
        }
        // No lock may read as off, or be changed, because its code cannot be read.
        guard !keychainLocked() else {
            return reply(done, context, ["error": "The iPhone cannot read the code now. Unlock the iPhone, then try again."])
        }
        switch fields["action"] as? String {
        case "state":
            let code = readStored() != nil
            // Before Face ID and the code were separate, Face ID always unlocked a code lock.
            if UserDefaults.standard.object(forKey: faceKey) == nil {
                UserDefaults.standard.set(code && biometry() != "none", forKey: faceKey)
            }
            // Keeps the cover's flag right after an update from a version without it.
            UserDefaults.standard.set(code || faceLock(), forKey: enabledKey)
            reply(done, context, ["code": code, "face": faceLock(), "biometry": biometry(), "wait": remainingWait()])
        case "set":
            guard !anyLock() || recentlyUnlocked() else {
                return reply(done, context, ["error": "Unlock with Face ID or the code before changing it."])
            }
            var salt = Data(count: 16)
            let random = salt.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, 16, $0.baseAddress!) }
            guard random == errSecSuccess else {
                return reply(done, context, ["error": "The iPhone could not make a secure code. Try again."])
            }
            let hash = digest(code, salt)
            guard !hash.isEmpty else {
                return reply(done, context, ["error": "The iPhone could not secure the code. Try again."])
            }
            let status = writeStored(Stored(salt: salt, hash: hash))
            guard status == errSecSuccess else {
                return reply(done, context, ["error": "The Keychain did not keep the code (error \(status))."])
            }
            resetFailures()
            UserDefaults.standard.set(true, forKey: enabledKey)
            reply(done, context, ["code": true])
        case "check":
            let wait = remainingWait()
            guard wait == 0 else { return reply(done, context, ["ok": false, "wait": wait]) }
            guard let stored = readStored() else {
                return reply(done, context, ["error": "The lock has no code. Turn it off and on again."])
            }
            let hash = digest(code, stored.salt)
            if !hash.isEmpty, hash == stored.hash {
                resetFailures()
                unlockedAt = Date()
                return reply(done, context, ["ok": true, "wait": 0])
            }
            let failures = UserDefaults.standard.integer(forKey: failuresKey) + 1
            UserDefaults.standard.set(failures, forKey: failuresKey)
            if failures >= freeTries {
                UserDefaults.standard.set(steadyNow() + waitLength(after: failures), forKey: waitUntilKey)
            }
            reply(done, context, ["ok": false, "wait": remainingWait()])
        case "clear":
            guard !anyLock() || recentlyUnlocked() else {
                return reply(done, context, ["error": "Unlock with Face ID or the code before turning the lock off."])
            }
            SecItemDelete(keychainQuery() as CFDictionary)
            UserDefaults.standard.set(faceLock(), forKey: enabledKey)
            unlockedAt = nil
            resetFailures()
            reply(done, context, ["code": false])
        case "faceOn", "faceOff":
            let on = fields["action"] as? String == "faceOn"
            // Turning it on needs a Face ID that just worked, so the lock cannot shut the person out.
            guard (!on || faceRecentlyWorked()) && (!anyLock() || recentlyUnlocked()) else {
                return reply(done, context, ["error": "Unlock with Face ID or the code before changing the lock."])
            }
            UserDefaults.standard.set(on, forKey: faceKey)
            if !on { unlockedAt = nil }
            UserDefaults.standard.set(on || readStored() != nil, forKey: enabledKey)
            reply(done, context, ["face": on])
        case "biometric":
            let authentication = LAContext()
            // Without a code lock there is nothing to fall back to: Face ID alone unlocks.
            authentication.localizedFallbackTitle = readStored() == nil ? "" : "Use code"
            // With only the code on, Face ID unlocks nothing until the code has just been entered.
            let counts = faceLock() || readStored() == nil || recentlyUnlocked()
            asking = true
            let trace = Cover.shared.hideForPrompt()
            authentication.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: "Unlock GoonCave") { ok, error in
                DispatchQueue.main.async { asking = false }
                if ok {
                    // On the main queue before the answer, so a `clear` that follows finds it.
                    return DispatchQueue.main.async {
                        faceWorkedAt = Date()
                        guard counts else { return reply(done, context, ["ok": false, "trace": trace]) }
                        resetFailures()
                        unlockedAt = Date()
                        reply(done, context, ["ok": true, "trace": trace])
                    }
                }
                switch (error as? LAError)?.code {
                case .userFallback:
                    reply(done, context, ["ok": false, "fallback": true, "trace": trace])
                case .biometryLockout:
                    reply(done, context, ["error": "\(biometryLabel()) is paused after too many tries. Lock the iPhone, unlock it with its code, then try again."])
                case .biometryNotAvailable, .biometryNotEnrolled:
                    reply(done, context, ["error": "\(biometryLabel()) is off for GoonCave. Turn it on in iOS Settings → GoonCave."])
                default:
                    let reason = "\(trace), error \((error as NSError?)?.code ?? 0)"
                    reply(done, context, ["ok": false, "fallback": false, "trace": reason])
                }
            }
        default:
            reply(done, context, ["error": "The lock does not know this request."])
        }
    }
}
