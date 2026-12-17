import AppKit
import NaturalLanguage
import SwiftUI
import Translation

public typealias Completion = @convention(c) (UInt64, UnsafePointer<CChar>?, Int32) -> Void

@_cdecl("mesh_translation_available")
public func available() -> Bool {
    if #available(macOS 15, *) { return true }
    return false
}

// All AppKit and translationTask lifetimes belong to the main actor. Only
// borrowed UTF-8 crosses the ABI, copied synchronously on either side.
@_cdecl("mesh_translate")
public func translate(_ id: UInt64, _ input: UnsafePointer<CChar>, _ callback: @escaping Completion) {
    guard #available(macOS 15, *) else { callback(id, nil, 3); return }
    let text = String(cString: input)
    Task { @MainActor in
        let job = Job(id, callback)
        job.start(text)
    }
}

@available(macOS 15, *)
@MainActor private final class Job {
    let id: UInt64
    var callback: Completion?
    var host: NSView?
    var work: Task<Void, Never>?
    var deadline: Task<Void, Never>?

    init(_ id: UInt64, _ callback: @escaping Completion) {
        self.id = id
        self.callback = callback
    }

    func finish(_ status: Int32, _ text: String? = nil) {
        guard let callback else { return }
        self.callback = nil
        deadline?.cancel()
        work?.cancel()
        host?.removeFromSuperview()
        host = nil
        if let text { text.withCString { callback(id, $0, status) } }
        else { callback(id, nil, status) }
    }

    func start(_ text: String) {
        deadline = Task {
            do { try await Task.sleep(nanoseconds: 15_000_000_000) }
            catch { return }
            finish(3)
        }
        work = Task {
            // Short Han phrases and mixed technical messages often get classified
            // as Latin languages. Keep Japanese and Korean scripts distinct.
            let han = text.range(of: #"\p{Han}"#, options: .regularExpression) != nil
            let kanaOrHangul = text.range(of: #"[\p{Hiragana}\p{Katakana}\p{Hangul}]"#, options: .regularExpression) != nil
            var detected = NLLanguageRecognizer.dominantLanguage(for: text)
            if han && !kanaOrHangul {
                detected = text.applyingTransform(StringTransform("Traditional-Simplified"), reverse: false) == text
                    ? .simplifiedChinese : .traditionalChinese
            } else if text.utf8.allSatisfy({ $0 < 128 }) && text.count <= 3 {
                finish(1)
                return
            }
            guard let detected, detected != .english, detected != .undetermined else {
                finish(1)
                return
            }
            let source = Locale.Language(identifier: detected.rawValue)
            let target = Locale.Language(identifier: "en")
            let status = await LanguageAvailability().status(from: source, to: target)
            guard callback != nil else { return }
            switch status {
            case .installed: break
            case .supported: finish(2); return
            default: finish(4); return
            }
            #if compiler(>=6.2)
            if #available(macOS 26, *) {
                await run(TranslationSession(installedSource: source, target: target), text)
                return
            }
            #endif
            guard let content = NSApp.mainWindow?.contentView else { finish(3); return }
            let view = NSHostingView(rootView: Color.clear.frame(width: 1, height: 1)
                .allowsHitTesting(false)
                .translationTask(source: source, target: target) { session in
                    await self.run(session, text)
                })
            host = view
            content.addSubview(view, positioned: .below, relativeTo: nil)
        }
    }

    func run(_ session: TranslationSession, _ text: String) async {
        guard callback != nil else { return }
        do {
            let result = try await session.translate(text)
            finish(0, result.targetText)
        } catch { finish(3) }
    }
}
