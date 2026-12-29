package org.harmonium.shizuku

// Harmonium Shizuku audio core — the platform-wide route (report §4).
//
// This code is meant to run INSIDE a Shizuku UserService, i.e. in a process with the adb shell
// UID (2000) and the shell SELinux domain. That is what gives it MODIFY_AUDIO_ROUTING (API 33+)
// and CAPTURE_VOICE_COMMUNICATION_OUTPUT (API 34+) without root. It mirrors what scrcpy does for
// playback capture (reflection over the hidden android.media.audiopolicy classes +
// AudioManager.registerAudioPolicyStatic), and adds an INJECTOR mix for the call uplink.
//
// Status: SKELETON, UNTESTED on a device. The single gate to test first is in README.md:
//   does an injector mix registered here actually feed a third-party app's microphone?
//
// Two capabilities:
//   capture(): record the call app's far-end (downlink) audio   -> demodulate the peer
//   inject():  present Harmonium audio as the call app's mic     -> modulate our voice
//
// Hidden APIs reached by reflection (names stable across 13–16; verify per device):
//   android.media.audiopolicy.AudioMix / AudioMix$Builder
//   android.media.audiopolicy.AudioMixingRule / AudioMixingRule$Builder
//   android.media.audiopolicy.AudioPolicy / AudioPolicy$Builder
//   AudioManager.registerAudioPolicyStatic(AudioPolicy)
//   AudioPolicy.createAudioRecordSink(AudioMix) / createAudioTrackSource(AudioMix)

import android.annotation.SuppressLint
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import java.lang.reflect.Proxy

@SuppressLint("PrivateApi", "SoonBlockedPrivateApi", "DiscouragedPrivateApi")
object AudioInjector {

    private const val SR = 48_000
    private const val TAG = "HarmoniumAudio"

    private val monoIn = AudioFormat.Builder()
        .setSampleRate(SR).setEncoding(AudioFormat.ENCODING_PCM_16BIT)
        .setChannelMask(AudioFormat.CHANNEL_IN_MONO).build()
    private val monoOut = AudioFormat.Builder()
        .setSampleRate(SR).setEncoding(AudioFormat.ENCODING_PCM_16BIT)
        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO).build()

    // ROUTE_FLAG_LOOP_BACK = 0x2 ; MIX_ROLE_INJECTOR = 1 (AudioMixingRule)
    private const val ROUTE_FLAG_LOOP_BACK = 0x2
    private const val MIX_ROLE_INJECTOR = 1

    /**
     * Register a recorder-capture mix matching the call app, and return an AudioRecord that reads
     * the audio the call app renders (its downlink / the far end). Android 13+; voice-comm stream
     * needs 14+ (CAPTURE_VOICE_COMMUNICATION_OUTPUT, which shell has on 14+).
     */
    fun captureCallDownlink(am: AudioManager, targetUid: Int): AudioRecord {
        val rule = mixingRuleBuilder()
            .matchUid(targetUid)                       // RULE_MATCH_UID
            .build()
        val mix = audioMixBuilder(rule)
            .setFormat(monoIn)
            .setRouteFlags(ROUTE_FLAG_LOOP_BACK)       // capture what the mix routes
            .build()
        val policy = audioPolicyBuilder().addMix(mix).build()
        registerPolicy(am, policy)
        return createAudioRecordSink(policy, mix)      // read far-end PCM here
    }

    /**
     * Register an INJECTOR mix that matches the call app's capture (its microphone input), and
     * return an AudioTrack we write to; what we write becomes the app's recorded mic audio.
     * Requires MODIFY_AUDIO_ROUTING (shell has it on API 33+).
     */
    fun injectAsMicrophone(am: AudioManager, targetUid: Int): AudioTrack {
        val rule = mixingRuleBuilder()
            // Match the call app's capture by UID and/or by VOICE_COMMUNICATION capture preset.
            .matchUid(targetUid)
            .setTargetMixRole(MIX_ROLE_INJECTOR)
            .build()
        val mix = audioMixBuilder(rule)
            .setFormat(monoOut)
            .setRouteFlags(ROUTE_FLAG_LOOP_BACK)
            .build()
        val policy = audioPolicyBuilder().addMix(mix).build()
        registerPolicy(am, policy)
        return createAudioTrackSource(policy, mix)     // write modem-decoded mic PCM here
    }

    // ---- reflection plumbing -------------------------------------------------------------

    private fun cls(n: String) = Class.forName(n)

    private fun mixingRuleBuilder(): MixingRuleB {
        val b = cls("android.media.audiopolicy.AudioMixingRule\$Builder")
            .getConstructor().newInstance()
        return MixingRuleB(b)
    }

    class MixingRuleB(val b: Any) {
        private val attrClass = AudioAttributes::class.java
        fun matchUid(uid: Int): MixingRuleB {
            // RULE_MATCH_UID = 0x4 in AudioMixingRule
            val RULE_MATCH_UID = 0x4
            b.javaClass.getMethod("addMixRule", Int::class.javaPrimitiveType, Any::class.java)
                .invoke(b, RULE_MATCH_UID, uid)
            return this
        }
        fun matchVoiceCommCapture(): MixingRuleB {
            // RULE_MATCH_ATTRIBUTE_CAPTURE_PRESET = 0x2, value = AudioAttributes with VOICE_COMMUNICATION
            val RULE_MATCH_ATTRIBUTE_CAPTURE_PRESET = 0x2
            val attr = AudioAttributes.Builder()
                .setInternalCapturePreset(MediaRecorder.AudioSource.VOICE_COMMUNICATION)
                .build()
            b.javaClass.getMethod("addMixRule", Int::class.javaPrimitiveType, Any::class.java)
                .invoke(b, RULE_MATCH_ATTRIBUTE_CAPTURE_PRESET, attr)
            return this
        }
        fun setTargetMixRole(role: Int): MixingRuleB {
            runCatching {
                b.javaClass.getMethod("setTargetMixRole", Int::class.javaPrimitiveType).invoke(b, role)
            }
            return this
        }
        fun build(): Any = b.javaClass.getMethod("build").invoke(b)
    }

    private fun audioMixBuilder(rule: Any): MixB {
        val b = cls("android.media.audiopolicy.AudioMix\$Builder")
            .getConstructor(cls("android.media.audiopolicy.AudioMixingRule")).newInstance(rule)
        return MixB(b)
    }

    class MixB(val b: Any) {
        fun setFormat(f: AudioFormat): MixB {
            b.javaClass.getMethod("setFormat", AudioFormat::class.java).invoke(b, f); return this }
        fun setRouteFlags(flags: Int): MixB {
            b.javaClass.getMethod("setRouteFlags", Int::class.javaPrimitiveType).invoke(b, flags); return this }
        fun build(): Any = b.javaClass.getMethod("build").invoke(b)
    }

    private fun audioPolicyBuilder(): PolicyB {
        // AudioPolicy.Builder(Context) — Shizuku UserService supplies a usable (fake) context.
        val ctx = FakeContext.get()
        val b = cls("android.media.audiopolicy.AudioPolicy\$Builder")
            .getConstructor(android.content.Context::class.java).newInstance(ctx)
        return PolicyB(b)
    }

    class PolicyB(val b: Any) {
        fun addMix(mix: Any): PolicyB {
            b.javaClass.getMethod("addMix", cls("android.media.audiopolicy.AudioMix"))
                .invoke(b, mix); return this }
        fun build(): Any = b.javaClass.getMethod("build").invoke(b)
        private fun cls(n: String) = Class.forName(n)
    }

    private fun registerPolicy(am: AudioManager, policy: Any) {
        // Static registration is what scrcpy uses from shell; it does not need an app context.
        val m = AudioManager::class.java.getMethod(
            "registerAudioPolicyStatic", cls("android.media.audiopolicy.AudioPolicy"))
        val r = m.invoke(am, policy) as Int
        check(r == 0) { "registerAudioPolicyStatic failed: $r (needs MODIFY_AUDIO_ROUTING / shell uid)" }
    }

    private fun createAudioRecordSink(policy: Any, mix: Any): AudioRecord =
        policy.javaClass.getMethod("createAudioRecordSink", cls("android.media.audiopolicy.AudioMix"))
            .invoke(policy, mix) as AudioRecord

    private fun createAudioTrackSource(policy: Any, mix: Any): AudioTrack =
        policy.javaClass.getMethod("createAudioTrackSource", cls("android.media.audiopolicy.AudioMix"))
            .invoke(policy, mix) as AudioTrack
}

/** A minimal Context for shell-uid use, as scrcpy's FakeContext does (ActivityThread.systemMain). */
object FakeContext {
    fun get(): android.content.Context {
        val at = Class.forName("android.app.ActivityThread")
        val main = at.getMethod("systemMain").invoke(null)
        return at.getMethod("getSystemContext").invoke(main) as android.content.Context
    }
    // See scrcpy's FakeContext.java for the full version (package name "com.android.shell", etc.).
    private val keepProxyImport = Proxy::class.java
}
