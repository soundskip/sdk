import java.io.File
import org.soundskip.mobile.*
import org.soundskip.mobile.Annotation

private inline fun <reified T : Throwable> expectError(block: () -> Unit): T {
    try { block() } catch (error: Throwable) {
        check(error is T) { "Expected ${T::class}, got $error" }
        return error
    }
    error("Expected ${T::class}")
}

fun main(args: Array<String>) {
    for (valid in listOf("", "ASCII", "e\u0301", "\u00e9", "\ud83d\ude00")) {
        check(checkedUtf16(valid) === valid)
    }
    for (invalid in listOf("\ud800", "\udfff", "a\ud800b", "\ud800\ud800", "\udc00\ud800")) {
        expectError<IllegalArgumentException> { checkedUtf16(invalid) }
    }
    val fixtures = File(args.single())
    val podcast = podcastKey(PodcastIdentityKind.GUID, "550e8400-e29b-41d4-a716-446655440000")
    check(podcast == "afb1442c28eb9c47bf841d58529be175f189b075c691b84b60325fb9e63839b4")
    val episode = episodeKey(podcast, "ep-1")
    check(episode == "0d8bc7f01150e89917e8e0e4de6cc4b425cf8780e0aa27a6866a5d8eeee0ca56")
    expectError<MobileException.InvalidInput> { podcastKey(PodcastIdentityKind.FEED, "") }
    expectError<MobileException.InvalidAnnotation> { Annotation.fromJson("{}") }
    PcmAudio.fromWav(File(fixtures, "reference.wav").path).use { reference ->
        reference.markVerified(MarkRequest(episode, 1500u, 2500u)).use { marked ->
            Annotation.fromJson(marked.toJson()).use { annotation ->
                check(annotation.episodeKey() == episode)
                PcmAudio.fromWav(File(fixtures, "listener.wav").path).use { listener ->
                    val result = listener.resolve(episode, annotation)
                    check(result.clock == Clock.PCM8_KHZ)
                    check(result.evidence == Evidence.EXACT_WHOLE_RENDITION_UNIQUE_ANCHORS)
                    check(result.intervals.single().startMs == 1900u)
                    check(result.intervals.single().endMs == 2900u)
                    expectError<MobileException.EpisodeMismatch> { listener.resolve("a".repeat(64), annotation) }
                }
                PcmAudio.fromSamples(List(40000) { 0.toShort() }).use { silent ->
                    val error = expectError<MobileException.MissingAnchor> { silent.resolve(episode, annotation) }
                    check(error.segment == 0u && error.side == AnchorSide.BEFORE)
                    expectError<MobileException.AmbiguousAnchor> {
                        silent.markVerified(MarkRequest(episode, 1500u, 2500u))
                    }
                }
            }
        }
    }
    val bytes = File(fixtures, "reference.mp3").readBytes()
    Mp3Audio.fromBytes(bytes).use { reference ->
        check(reference.frameCount() == 80u && reference.sampleRate() == 44100u)
        reference.markVerified(MarkRequest(episode, reference.boundaryMs(8u), reference.boundaryMs(20u))).use { annotation ->
            Mp3Audio.fromPath(File(fixtures, "listener.mp3").path).use { listener ->
                val result = listener.resolve(episode, annotation)
                check(result.clock == Clock.ENCODED_MP3_FRAMES)
                check(result.intervals.single().startMs == 313u && result.intervals.single().endMs == 626u)
            }
            Mp3Audio.fromPath(File(fixtures, "duplicate.mp3").path).use { repeated ->
                val error = expectError<MobileException.AmbiguousAnchor> { repeated.resolve(episode, annotation) }
                check(error.segment == 0u && error.side == AnchorSide.BEFORE)
            }
            expectError<MobileException.InvalidAudio> {
                reference.markVerified(MarkRequest(episode, 209u, 522u))
            }
        }
    }
    check(renditionId(File(fixtures, "reference.mp3").path).length == 64)
    playbackSmoke(fixtures, episode)
    println("Kotlin/JNA smoke passed")
}

private class Observer(private val stop: Boolean = false, private val cancel: LocalPlayback? = null) : PlaybackObserver {
    var samples = 0uL
    override fun onProgress(progress: PlaybackProgress): Boolean {
        if (progress is PlaybackProgress.Decoded) {
            samples = progress.outputSamples
            cancel?.cancel()
            return !stop
        }
        return true
    }
}

private fun playbackSmoke(fixtures: File, episode: String) {
    fun path(name: String) = File(fixtures, name).path
    val request = MarkRequest(episode, 4000u, 8000u)
    val trusted = defaultPlaybackOptions().copy(completeness = InputCompleteness.CALLER_VERIFIED_COMPLETE)
    LocalPlayback(defaultPlaybackOptions()).use { safe ->
        val json = safe.markNormalizedFile(path("colored.wav"), request, null)
        val progress = Observer()
        val result = safe.resolveFile(checkedUtf16(path("colored.wav")), checkedUtf16(episode), checkedUtf16(json), progress)
        check(result.exact.clock == Clock.DECODED_PCM8_KHZ)
        check(result.exact.intervals.single().startMs == 4000u)
        check(result.decode!!.end == DecodeEnd.DECLARED_DURATION_REACHED)
        check(result.decode!!.outputSamples == 96000uL && progress.samples == 96000uL)
        expectError<MobileException.EpisodeMismatch> { safe.resolveFile(path("colored.wav"), "b".repeat(64), json, null) }
        expectError<MobileException.AmbiguousAnchor> { safe.resolveFile(path("repeated.wav"), episode, json, null) }
        expectError<MobileException.Cancelled> { safe.resolveFile(path("colored.wav"), episode, json, Observer(stop = true)) }
        val late = object : PlaybackObserver {
            override fun onProgress(progress: PlaybackProgress) = progress !is PlaybackProgress.Exact
        }
        expectError<MobileException.Cancelled> { safe.resolveFile(path("colored.wav"), episode, json, late) }
        val document = safe.markAcousticFile(path("colored.wav"), 32019uL, 64043uL, true, null)
        check(defaultAcousticPolicy().requireKnownInside)
        val known = safe.resolveAcousticFile(path("colored.wav"), document, defaultAcousticPolicy(), null)
        check(known.clock == Clock.DECODED_PCM8_KHZ && known.gap == AcousticGapEvidence.KNOWN_MARKED_AUDIO)
        check(known.interval!!.startSample == 32019uL && known.before.unique && known.after.unique)
        val unknown = safe.resolveAcousticFile(path("unknown.wav"), document, defaultAcousticPolicy(), null)
        check(unknown.gap == AcousticGapEvidence.UNKNOWN && unknown.interval == null)
        check(unknown.withheld == AcousticWithheld.UNKNOWN_GAP)
        val boundaryOnly = safe.resolveAcousticFile(path("unknown.wav"), document, defaultAcousticPolicy().copy(requireKnownInside = false), null)
        check(boundaryOnly.gap == AcousticGapEvidence.UNKNOWN && boundaryOnly.interval != null)
        val noInside = safe.markAcousticFile(path("colored.wav"), 32019uL, 64043uL, false, null)
        check(safe.resolveAcousticFile(path("colored.wav"), noInside, defaultAcousticPolicy(), null).interval == null)
        expectError<MobileException.InvalidAcoustic> { safe.resolveAcousticFile(path("colored.wav"), "{}", defaultAcousticPolicy(), null) }
        expectError<MobileException.UnverifiedCompletion> { safe.markNormalizedFile(path("normalized.aac"), request, null) }
        val truncated = expectError<MobileException> { safe.resolveAcousticFile(path("truncated.m4a"), document, defaultAcousticPolicy(), null) }
        check(truncated is MobileException.InvalidAudio || truncated is MobileException.Io)
        LocalPlayback(trusted).use { player ->
            for (extension in listOf("wav", "mp3", "aac", "m4a")) {
                val encodedPath = path("normalized.$extension")
                val encoded = player.markNormalizedFile(encodedPath, request, null)
                val resolved = player.resolveFile(encodedPath, episode, encoded, null)
                check(resolved.exact.clock == Clock.DECODED_PCM8_KHZ)
                check(resolved.exact.intervals.single().startMs == 4000u && resolved.exact.intervals.single().endMs == 8000u)
                check(resolved.decode!!.outputSamples > 0uL)
                if (extension == "aac") check(resolved.decode!!.end == DecodeEnd.CALLER_VERIFIED_EOF)
                if (extension == "aac" || extension == "m4a") {
                    expectError<MobileException.MissingAnchor> { player.resolveFile(encodedPath, episode, json, null) }
                    val acoustic = player.resolveAcousticFile(encodedPath, document, defaultAcousticPolicy(), null)
                    check(acoustic.gap == AcousticGapEvidence.KNOWN_MARKED_AUDIO && acoustic.interval != null)
                    val priming = if (extension == "aac") 1024uL else 171uL
                    val start = acoustic.interval!!.startSample.toLong()
                    check(kotlin.math.abs(start - (32019uL + priming).toLong()) <= 64)
                }
            }
            Mp3Audio.fromPath(path("reference.mp3")).use { mp3 ->
                mp3.markVerified(MarkRequest(episode, mp3.boundaryMs(8u), mp3.boundaryMs(20u))).use { mark ->
                    expectError<MobileException.UnverifiedCompletion> { safe.resolveFile(path("listener.mp3"), episode, mark.toJson(), null) }
                    val raw = player.resolveFile(path("listener.mp3"), episode, mark.toJson(), null)
                    check(raw.exact.clock == Clock.ENCODED_MP3_FRAMES && raw.decode == null)
                    check(raw.exact.intervals.single().startMs == 313u)
                }
            }
        }
        LocalPlayback(defaultPlaybackOptions()).use { cancelled ->
            expectError<MobileException.Cancelled> { cancelled.resolveFile(path("colored.wav"), episode, json, Observer(cancel = cancelled)) }
            expectError<MobileException.Cancelled> { cancelled.resolveFile("does-not-exist", episode, json, null) }
        }
        LocalPlayback(defaultPlaybackOptions().copy(maxOutputSamples = 64000uL)).use { limited ->
            expectError<MobileException.InvalidAudio> { limited.resolveFile(path("colored.wav"), episode, json, null) }
        }
    }
}
