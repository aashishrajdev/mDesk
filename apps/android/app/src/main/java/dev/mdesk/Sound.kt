package dev.mdesk

import android.Manifest.permission.RECORD_AUDIO
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.projection.MediaProjection
import android.os.Build
import kotlin.concurrent.thread

// Sound goes over as `SoundSender` in the core has it: 48,000 times a second left and right, as 16 bit.
private const val RATE = 48_000
private const val MS = RATE / 1000 * 4 // bytes

private fun format(sides: Int) =
    AudioFormat.Builder().setSampleRate(RATE).setEncoding(AudioFormat.ENCODING_PCM_16BIT).setChannelMask(sides).build()

/** Plays what the computer plays. */
object Speaker {
    private var track: AudioTrack? = null
    private var written = 0L

    @Synchronized
    fun use(on: Boolean) {
        if (on == (track != null)) return
        track?.release()
        track = null
        written = 0
        if (!on) return
        val media = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build()
        track = AudioTrack.Builder().setAudioAttributes(media).setAudioFormat(format(AudioFormat.CHANNEL_OUT_STEREO))
            .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
            .setBufferSizeInBytes(120 * MS) // what doesn't fit is left out, so it is never further behind
            .build().apply {
                if (Build.VERSION.SDK_INT >= 31) startThresholdInFrames = RATE / 50
                play()
            }
    }

    @Synchronized
    fun play(sound: ByteArray) {
        val track = track ?: return
        // It ran out. 60 ms of silence, so that a late part is no gap.
        if (track.playbackHeadPosition.toUInt().toLong() >= written) write(track, ByteArray(60 * MS))
        write(track, sound)
    }

    private fun write(track: AudioTrack, sound: ByteArray) {
        written += maxOf(0, track.write(sound, 0, sound.size, AudioTrack.WRITE_NON_BLOCKING)) / 4
    }
}

/** What other apps play here, on its way to the computer. Meanwhile this phone is quiet. Some apps don't allow it. */
@SuppressLint("MissingPermission") // only made when `allowed`
class Listener(projection: MediaProjection, private val audio: AudioManager) {
    private val record = AudioRecord.Builder().setAudioFormat(format(AudioFormat.CHANNEL_IN_STEREO))
        .setAudioPlaybackCaptureConfig(
            AudioPlaybackCaptureConfiguration.Builder(projection).addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                .addMatchingUsage(AudioAttributes.USAGE_GAME).addMatchingUsage(AudioAttributes.USAGE_UNKNOWN).build(),
        ).build()

    /** Not when the user did it already: then it stays quiet afterwards, too. */
    private val hushed = !audio.isStreamMute(AudioManager.STREAM_MUSIC)

    @Volatile
    private var on = true

    init {
        record.startRecording()
        if (hushed) audio.adjustStreamVolume(AudioManager.STREAM_MUSIC, AudioManager.ADJUST_MUTE, 0)
        thread(name = "sound") {
            val part = ByteArray(10 * MS)
            while (on) {
                val size = record.read(part, 0, part.size)
                if (size < 0 || !Core.sound(part.copyOf(size))) break
            }
            record.release()
        }
    }

    fun stop() {
        on = false
        if (hushed) audio.adjustStreamVolume(AudioManager.STREAM_MUSIC, AudioManager.ADJUST_UNMUTE, 0)
    }

    companion object {
        fun allowed(context: Context) = context.checkSelfPermission(RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
    }
}
