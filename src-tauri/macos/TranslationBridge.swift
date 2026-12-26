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
public func translate(_ id: UInt64, _ input: UnsafePointer<CChar>, _ language: UnsafePointer<CChar>, _ mode: UInt8, _ selection: Bool, _ callback: @escaping Completion) {
    guard #available(macOS 15, *) else { callback(id, nil, 3); return }
    let text = String(cString: input)
    let code = String(cString: language)
    Task { @MainActor in
        let job = Job(id, callback)
        if selection {
            job.selectionHost = NSApp.windows.first { $0.identifier?.rawValue == "mesh-selection" && $0.isVisible }
            guard job.selectionHost != nil else { job.finish(3); return }
        }
        job.start(text, code, mode)
    }
}

@available(macOS 15, *)
@MainActor private final class Job {
    let id: UInt64
    var callback: Completion?
    var selectionHost: NSWindow?
    // Chrome owns the foreground. A detached host lets macOS 15 run its
    // SwiftUI translation task without activating or restoring a chat window.
    var backgroundWindow: NSWindow?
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
        backgroundWindow = nil
        if let text { text.withCString { callback(id, $0, status) } }
        else { callback(id, nil, status) }
    }

    // 0 translates installed pairs only, 1 lists targets, 2 explicitly prepares a pair.
    // 3 translates installed pairs for the browser without requiring a main window.
    func start(_ text: String, _ code: String, _ mode: UInt8) {
        deadline = Task {
            do { try await Task.sleep(nanoseconds: mode == 2 ? 300_000_000_000 : 15_000_000_000) }
            catch { return }
            finish(3)
        }
        work = Task {
            let availability = LanguageAvailability()
            let target = Locale.Language(identifier: code)
            if mode == 1 {
                var choices: [String: Bool] = [:]
                for language in await availability.supportedLanguages {
                    guard callback != nil else { return }
                    let source = Locale.Language(identifier: language.languageCode == "en" ? "zh-Hans" : "en")
                    choices[language.minimalIdentifier] = await availability.status(from: source, to: language) == .installed
                }
                guard let data = try? JSONEncoder().encode(choices) else { finish(3); return }
                finish(0, String(decoding: data, as: UTF8.self))
                return
            }
            if mode == 2 && text.isEmpty {
                let source = Locale.Language(identifier: target.languageCode == "en" ? "zh-Hans" : "en")
                attach(source, target, nil)
                return
            }
            // Short Han phrases and mixed technical messages often get classified
            // as Latin languages. Keep Japanese and Korean scripts distinct.
            let han = text.range(of: #"\p{Han}"#, options: .regularExpression) != nil
            let kanaOrHangul = text.range(of: #"[\p{Hiragana}\p{Katakana}\p{Hangul}]"#, options: .regularExpression) != nil
            var detected = NLLanguageRecognizer.dominantLanguage(for: text)
            if han && !kanaOrHangul {
                detected = text.applyingTransform(StringTransform("Traditional-Simplified"), reverse: false) == text
                    ? .simplifiedChinese : .traditionalChinese
            } else if target.languageCode == "en" && text.utf8.allSatisfy({ $0 < 128 }) && text.count <= 3 {
                finish(1)
                return
            }
            guard let detected, detected != .undetermined else {
                finish(1)
                return
            }
            let source = Locale.Language(identifier: detected.rawValue)
            guard source.languageCode != target.languageCode else { finish(1); return }
            // Only an explicit download from a message or draft may prepare its detected pair.
            if mode == 2 {
                guard callback != nil else { return }
                attach(source, target, text, prepare: true)
                return
            }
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
            if mode == 3 {
                backgroundWindow = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1, height: 1),
                                            styleMask: .borderless, backing: .buffered, defer: false)
            }
            attach(source, target, text)
        }
    }

    func attach(_ source: Locale.Language, _ target: Locale.Language, _ text: String?, prepare: Bool = false) {
        // A nonactivating selection panel can be key while the chat window is hidden.
        if selectionHost?.isVisible == false { finish(3); return }
        guard let content = (backgroundWindow ?? selectionHost ?? NSApp.mainWindow)?.contentView else { finish(3); return }
        let view = NSHostingView(rootView: Color.clear.frame(width: 1, height: 1)
            .allowsHitTesting(false)
            .translationTask(source: source, target: target) { session in
                await self.run(session, text, prepare: prepare)
            })
        host = view
        content.addSubview(view, positioned: .below, relativeTo: nil)
    }

    func run(_ session: TranslationSession, _ text: String?, prepare: Bool = false) async {
        guard callback != nil else { return }
        do {
            if prepare || text == nil {
                do { try await session.prepareTranslation() }
                catch { finish(prepare ? 2 : 3); return }
                guard callback != nil else { return }
            }
            guard let text else { finish(0); return }
            let result = try await session.translate(text)
            finish(0, result.targetText)
        } catch { finish(3) }
    }
}
