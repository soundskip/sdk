import Foundation
import SoundskipMobile

@main
struct Smoke {
    static func main() throws {
        let fixtures = URL(fileURLWithPath: CommandLine.arguments[1])
        func path(_ name: String) -> String { fixtures.appendingPathComponent(name).path }
        let podcast = try podcastKey(kind: .guid, identifier: "550e8400-e29b-41d4-a716-446655440000")
        precondition(podcast == "afb1442c28eb9c47bf841d58529be175f189b075c691b84b60325fb9e63839b4")
        let episode = try episodeKey(podcastKey: podcast, guid: "ep-1")
        precondition(episode == "0d8bc7f01150e89917e8e0e4de6cc4b425cf8780e0aa27a6866a5d8eeee0ca56")
        do {
            _ = try podcastKey(kind: .feed, identifier: "")
            preconditionFailure("Expected invalid identity")
        } catch MobileError.InvalidInput { }
        do {
            _ = try Annotation.fromJson(json: "{}")
            preconditionFailure("Expected invalid annotation")
        } catch MobileError.InvalidAnnotation { }
        let reference = try PcmAudio.fromWav(path: path("reference.wav"))
        let marked = try reference.markVerified(request: MarkRequest(episodeKey: episode, startMs: 1500, endMs: 2500))
        let annotation = try Annotation.fromJson(json: marked.toJson())
        precondition(annotation.episodeKey() == episode)
        let listener = try PcmAudio.fromWav(path: path("listener.wav"))
        let pcm = try listener.resolve(episodeKey: episode, annotation: annotation)
        precondition(pcm.clock == .pcm8Khz && pcm.evidence == .exactWholeRenditionUniqueAnchors)
        precondition(pcm.intervals.count == 1 && pcm.intervals[0].startMs == 1900 && pcm.intervals[0].endMs == 2900)
        do {
            _ = try listener.resolve(episodeKey: String(repeating: "a", count: 64), annotation: annotation)
            preconditionFailure("Expected episode mismatch")
        } catch MobileError.EpisodeMismatch { }
        let silent = PcmAudio.fromSamples(samples: [Int16](repeating: 0, count: 40000))
        do {
            _ = try silent.resolve(episodeKey: episode, annotation: annotation)
            preconditionFailure("Expected missing anchor")
        } catch MobileError.MissingAnchor(let segment, let side) {
            precondition(segment == 0 && side == .before)
        }
        do {
            _ = try silent.markVerified(request: MarkRequest(episodeKey: episode, startMs: 1500, endMs: 2500))
            preconditionFailure("Expected ambiguous anchor")
        } catch MobileError.AmbiguousAnchor { }
        let bytes = try Data(contentsOf: URL(fileURLWithPath: path("reference.mp3")))
        let mp3 = try Mp3Audio.fromBytes(bytes: bytes)
        precondition(mp3.frameCount() == 80 && mp3.sampleRate() == 44100)
        let mp3Annotation = try mp3.markVerified(request: MarkRequest(
            episodeKey: episode, startMs: mp3.boundaryMs(frame: 8), endMs: mp3.boundaryMs(frame: 20)))
        let localMp3 = try Mp3Audio.fromPath(path: path("listener.mp3"))
        let result = try localMp3.resolve(episodeKey: episode, annotation: mp3Annotation)
        precondition(result.clock == .encodedMp3Frames)
        precondition(result.intervals.count == 1 && result.intervals[0].startMs == 313 && result.intervals[0].endMs == 626)
        let repeated = try Mp3Audio.fromPath(path: path("duplicate.mp3"))
        do {
            _ = try repeated.resolve(episodeKey: episode, annotation: mp3Annotation)
            preconditionFailure("Expected ambiguous anchor")
        } catch MobileError.AmbiguousAnchor(let segment, let side) {
            precondition(segment == 0 && side == .before)
        }
        do {
            _ = try mp3.markVerified(request: MarkRequest(episodeKey: episode, startMs: 209, endMs: 522))
            preconditionFailure("Expected invalid frame boundary")
        } catch MobileError.InvalidAudio { }
        let rendition = try renditionId(path: path("reference.mp3"))
        precondition(rendition.count == 64)
        try playbackSmoke(fixtures: fixtures, episode: episode)
        print("Swift smoke passed")
    }
}

// NSLock protects the only mutable callback state, including cross-thread reads.
private final class Observer: PlaybackObserver, @unchecked Sendable {
    private let lock = NSLock()
    private var storedSamples: UInt64 = 0
    var samples: UInt64 {
        lock.lock()
        defer { lock.unlock() }
        return storedSamples
    }
    let stop: Bool
    let cancel: LocalPlayback?
    init(stop: Bool = false, cancel: LocalPlayback? = nil) {
        self.stop = stop
        self.cancel = cancel
    }
    func onProgress(progress: PlaybackProgress) -> Bool {
        if case .decoded(_, _, let outputSamples) = progress {
            lock.lock()
            storedSamples = outputSamples
            lock.unlock()
            cancel?.cancel()
            return !stop
        }
        return true
    }
}

private final class LateStop: PlaybackObserver {
    func onProgress(progress: PlaybackProgress) -> Bool {
        if case .exact = progress { return false }
        return true
    }
}

private func playbackSmoke(fixtures: URL, episode: String) throws {
    func path(_ name: String) -> String { fixtures.appendingPathComponent(name).path }
    let request = MarkRequest(episodeKey: episode, startMs: 4000, endMs: 8000)
    let safe = try LocalPlayback(options: defaultPlaybackOptions())
    let json = try safe.markNormalizedFile(path: path("colored.wav"), request: request, observer: nil)
    let progress = Observer()
    let result = try safe.resolveFile(path: path("colored.wav"), episodeKey: episode, annotationJson: json, observer: progress)
    precondition(result.exact.clock == .decodedPcm8Khz && result.exact.intervals[0].startMs == 4000)
    precondition(result.decode!.end == .declaredDurationReached)
    precondition(result.decode!.outputSamples == 96000 && progress.samples == 96000)
    do {
        _ = try safe.resolveFile(path: path("colored.wav"), episodeKey: String(repeating: "b", count: 64), annotationJson: json, observer: nil)
        preconditionFailure("Expected episode mismatch")
    } catch MobileError.EpisodeMismatch { }
    do {
        _ = try safe.resolveFile(path: path("repeated.wav"), episodeKey: episode, annotationJson: json, observer: nil)
        preconditionFailure("Expected ambiguous anchor")
    } catch MobileError.AmbiguousAnchor { }
    for observer: PlaybackObserver in [Observer(stop: true), LateStop()] {
        do {
            _ = try safe.resolveFile(path: path("colored.wav"), episodeKey: episode, annotationJson: json, observer: observer)
            preconditionFailure("Expected cancellation")
        } catch MobileError.Cancelled { }
    }
    let document = try safe.markAcousticFile(path: path("colored.wav"), startSample: 32019, endSample: 64043, includeInside: true, observer: nil)
    precondition(defaultAcousticPolicy().requireKnownInside)
    let known = try safe.resolveAcousticFile(path: path("colored.wav"), documentJson: document, policy: defaultAcousticPolicy(), observer: nil)
    precondition(known.clock == .decodedPcm8Khz && known.gap == .knownMarkedAudio)
    precondition(known.interval!.startSample == 32019 && known.before.unique && known.after.unique)
    let unknown = try safe.resolveAcousticFile(path: path("unknown.wav"), documentJson: document, policy: defaultAcousticPolicy(), observer: nil)
    precondition(unknown.gap == .unknown && unknown.interval == nil && unknown.withheld == .unknownGap)
    var boundaryPolicy = defaultAcousticPolicy()
    boundaryPolicy.requireKnownInside = false
    let boundaryOnly = try safe.resolveAcousticFile(path: path("unknown.wav"), documentJson: document, policy: boundaryPolicy, observer: nil)
    precondition(boundaryOnly.gap == .unknown && boundaryOnly.interval != nil)
    let noInside = try safe.markAcousticFile(path: path("colored.wav"), startSample: 32019, endSample: 64043, includeInside: false, observer: nil)
    let withheld = try safe.resolveAcousticFile(path: path("colored.wav"), documentJson: noInside, policy: defaultAcousticPolicy(), observer: nil)
    precondition(withheld.interval == nil)
    do {
        _ = try safe.resolveAcousticFile(path: path("colored.wav"), documentJson: "{}", policy: defaultAcousticPolicy(), observer: nil)
        preconditionFailure("Expected invalid acoustic document")
    } catch MobileError.InvalidAcoustic { }
    do {
        _ = try safe.markNormalizedFile(path: path("normalized.aac"), request: request, observer: nil)
        preconditionFailure("Expected unverified completion")
    } catch MobileError.UnverifiedCompletion { }
    do {
        _ = try safe.resolveAcousticFile(path: path("truncated.m4a"), documentJson: document, policy: defaultAcousticPolicy(), observer: nil)
        preconditionFailure("Expected invalid audio")
    } catch MobileError.InvalidAudio { } catch MobileError.Io { }
    var options = defaultPlaybackOptions()
    options.completeness = .callerVerifiedComplete
    let trusted = try LocalPlayback(options: options)
    for ext in ["wav", "mp3", "aac", "m4a"] {
        let encodedPath = path("normalized.\(ext)")
        let encoded = try trusted.markNormalizedFile(path: encodedPath, request: request, observer: nil)
        let resolved = try trusted.resolveFile(path: encodedPath, episodeKey: episode, annotationJson: encoded, observer: nil)
        precondition(resolved.exact.clock == .decodedPcm8Khz)
        precondition(resolved.exact.intervals[0].startMs == 4000 && resolved.exact.intervals[0].endMs == 8000)
        precondition(resolved.decode!.outputSamples > 0)
        if ext == "aac" { precondition(resolved.decode!.end == .callerVerifiedEof) }
        if ext == "aac" || ext == "m4a" {
            do {
                _ = try trusted.resolveFile(path: encodedPath, episodeKey: episode, annotationJson: json, observer: nil)
                preconditionFailure("Expected reencoding to invalidate exact anchors")
            } catch MobileError.MissingAnchor { }
            let acoustic = try trusted.resolveAcousticFile(path: encodedPath, documentJson: document, policy: defaultAcousticPolicy(), observer: nil)
            precondition(acoustic.gap == .knownMarkedAudio && acoustic.interval != nil)
            let priming = ext == "aac" ? 1024 : 171
            precondition(abs(Int64(acoustic.interval!.startSample) - Int64(32019 + priming)) <= 64)
        }
    }
    let mp3 = try Mp3Audio.fromPath(path: path("reference.mp3"))
    let mark = try mp3.markVerified(request: MarkRequest(episodeKey: episode, startMs: mp3.boundaryMs(frame: 8), endMs: mp3.boundaryMs(frame: 20)))
    do {
        _ = try safe.resolveFile(path: path("listener.mp3"), episodeKey: episode, annotationJson: mark.toJson(), observer: nil)
        preconditionFailure("Expected raw MP3 completeness assertion")
    } catch MobileError.UnverifiedCompletion { }
    let raw = try trusted.resolveFile(path: path("listener.mp3"), episodeKey: episode, annotationJson: mark.toJson(), observer: nil)
    precondition(raw.exact.clock == .encodedMp3Frames && raw.decode == nil && raw.exact.intervals[0].startMs == 313)
    let cancelled = try LocalPlayback(options: defaultPlaybackOptions())
    do {
        _ = try cancelled.resolveFile(path: path("colored.wav"), episodeKey: episode, annotationJson: json, observer: Observer(cancel: cancelled))
        preconditionFailure("Expected cancellation")
    } catch MobileError.Cancelled { }
    do {
        _ = try cancelled.resolveFile(path: "does-not-exist", episodeKey: episode, annotationJson: json, observer: nil)
        preconditionFailure("Expected sticky cancellation")
    } catch MobileError.Cancelled { }
    var limitedOptions = defaultPlaybackOptions()
    limitedOptions.maxOutputSamples = 64000
    let limited = try LocalPlayback(options: limitedOptions)
    do {
        _ = try limited.resolveFile(path: path("colored.wav"), episodeKey: episode, annotationJson: json, observer: nil)
        preconditionFailure("Expected output limit")
    } catch MobileError.InvalidAudio { }
}
