import Foundation
import AVFoundation
import Speech

// The WebView owns capture. This adapter never opens an audio device or writes a file.
@available(macOS 10.15, *)
private final class SpeechTake {
    static let queue = DispatchQueue(label: "mesh.speech")
    static var current: SpeechTake?
    let id: String
    let recognizer: SFSpeechRecognizer
    let request = SFSpeechAudioBufferRecognitionRequest()
    let done = DispatchSemaphore(value: 0)
    var task: SFSpeechRecognitionTask?
    var text = ""
    var final = false
    var failed = false
    var ending = false
    var samples = 0

    init(_ id: String, _ recognizer: SFSpeechRecognizer) {
        self.id = id
        self.recognizer = recognizer
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = true
        if #available(macOS 13, *) { request.addsPunctuation = true }
    }
    func retire() {
        guard Self.current === self else { return }
        Self.current = nil
        task?.cancel()
        done.signal()
    }
    func append(_ pcm: UnsafePointer<Int16>, _ count: Int) -> String {
        guard !failed, !ending, !final else { return "!failed" }
        samples += count
        guard samples <= 16000 * 61,
              let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000,
                                         channels: 1, interleaved: false),
              let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(count)),
              let channel = buffer.int16ChannelData else { return "!failed" }
        if task == nil {
            task = recognizer.recognitionTask(with: request) { [weak self] result, error in
                let words = result?.bestTranscription.formattedString
                let complete = result?.isFinal == true
                Self.queue.async { [weak self] in
                    guard let take = self, Self.current === take, !take.final, !take.failed else { return }
                    if let words { take.text = words }
                    // Only endAudio establishes the boundary of the complete recording.
                    // An early final result may omit buffered or later speech.
                    take.final = complete && take.ending && error == nil
                    take.failed = error != nil || (complete && !take.ending)
                    if complete || take.failed { take.done.signal() }
                }
            }
        }
        buffer.frameLength = AVAudioFrameCount(count)
        channel[0].update(from: pcm, count: count)
        request.append(buffer)
        return text
    }
    // Only called from a Rust blocking worker. Never wait on the callback queue.
    static func run(_ id: String, _ action: String, _ pcm: UnsafePointer<Int16>, _ count: Int) -> String {
        // Capability checks never request permission, start a task or touch current.
        if action == "permissions" {
            let mic = AVCaptureDevice.authorizationStatus(for: .audio)
            let microphoneDenied = mic == .denied || mic == .restricted
            let speech = SFSpeechRecognizer.authorizationStatus()
            let speechDenied = speech == .denied || speech == .restricted
            if microphoneDenied && speechDenied { return "both" }
            if microphoneDenied { return "microphone" }
            return speechDenied ? "speech" : ""
        }
        if action.hasPrefix("start:") || action.hasPrefix("check:") {
            let locale = String(action.dropFirst(6))
            guard let recognizer = SFSpeechRecognizer(locale: Locale(identifier: locale)),
                  recognizer.locale.identifier.replacingOccurrences(of: "_", with: "-").lowercased() == locale.lowercased() else { return "!unsupported" }
            guard recognizer.supportsOnDeviceRecognition else { return "!setup" }
            if action.hasPrefix("check:") { return recognizer.isAvailable ? "ready" : "!busy" }
            if SFSpeechRecognizer.authorizationStatus() == .notDetermined {
                let signal = DispatchSemaphore(value: 0)
                SFSpeechRecognizer.requestAuthorization { _ in signal.signal() }
                _ = signal.wait(timeout: .now() + 45)
            }
            guard SFSpeechRecognizer.authorizationStatus() == .authorized else { return "!permission" }
            guard recognizer.isAvailable else { return "!busy" }
            return queue.sync {
                let take = SpeechTake(id, recognizer)
                current?.retire()
                current = take
                return ""
            }
        }
        guard let take = queue.sync(execute: { current?.id == id ? current : nil }) else { return "!failed" }
        if action == "finish" {
            let pending = queue.sync { () -> Bool in
                guard current === take, !take.ending else { return false }
                guard take.task != nil, !take.failed else {
                    take.retire()
                    return false
                }
                take.ending = true
                take.request.endAudio()
                return true
            }
            guard pending else { return "!failed" }
            _ = take.done.wait(timeout: .now() + 5)
            return queue.sync {
                defer { take.retire() }
                return current === take && take.final && !take.text.isEmpty ? take.text : "!failed"
            }
        }
        return queue.sync {
            guard current === take else { return "!failed" }
            if action == "cancel" { take.retire(); return "" }
            return take.append(pcm, count)
        }
    }
}

@_cdecl("mesh_speech")
public func meshSpeech(_ id: UnsafePointer<CChar>, _ action: UnsafePointer<CChar>,
                       _ pcm: UnsafePointer<Int16>, _ count: Int) -> UnsafeMutablePointer<CChar>? {
    if #available(macOS 10.15, *) {
        return autoreleasepool {
            strdup(SpeechTake.run(String(cString: id), String(cString: action), pcm, count))
        }
    }
    return strdup("!unsupported")
}
