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
    println("Kotlin/JNA smoke passed")
}
