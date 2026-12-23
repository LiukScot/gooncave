import AuthenticationServices
import UIKit

// The app loads this library at startup; see src-tauri/src/photos.rs. Google refuses to sign
// people in inside an app's own web page, so the system's sign-in sheet shows its page.

/// Keeps the sheet and its window provider alive while the sheet is shown. Main queue only.
private var shown: (session: ASWebAuthenticationSession, anchor: Anchor)?

private final class Anchor: NSObject, ASWebAuthenticationPresentationContextProviding {
    let window: UIWindow
    init(window: UIWindow) { self.window = window }
    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor { window }
}

/// Opens the page `url` of the request and waits for an address that starts with its `scheme`.
/// Answers `{"url": …}`, `{"closed": true}` when the person closed the sheet, or `{"error": …}`.
@_cdecl("gooncave_sign_in")
public func signIn(_ request: UnsafePointer<CChar>, _ done: Done, _ context: UnsafeMutableRawPointer?) {
    let fields = (try? JSONSerialization.jsonObject(with: Data(String(cString: request).utf8))) as? [String: String] ?? [:]
    DispatchQueue.main.async {
        guard let url = fields["url"].flatMap({ URL(string: $0) }), let scheme = fields["scheme"] else {
            return reply(done, context, ["error": "The sign-in page has no address."])
        }
        let window = UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .first { $0.activationState == .foregroundActive }?
            .windows.first(where: \.isKeyWindow)
        guard let window else {
            return reply(done, context, ["error": "GoonCave has no window to show the sign-in in."])
        }
        let anchor = Anchor(window: window)
        let session = ASWebAuthenticationSession(url: url, callbackURLScheme: scheme) { answer, error in
            DispatchQueue.main.async { shown = nil }
            if let answer {
                reply(done, context, ["url": answer.absoluteString])
            } else if (error as? ASWebAuthenticationSessionError)?.code == .canceledLogin {
                reply(done, context, ["closed": true])
            } else {
                reply(done, context, ["error": error?.localizedDescription ?? "The sign-in did not finish."])
            }
        }
        session.presentationContextProvider = anchor
        shown = (session, anchor)
        // When it cannot start, the system does not call the handler above.
        if !session.start() {
            shown = nil
            reply(done, context, ["error": "The sign-in page could not open."])
        }
    }
}
