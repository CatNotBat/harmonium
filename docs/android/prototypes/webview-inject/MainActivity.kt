package org.harmonium.webview

// Harmonium WebView host — the "be your own web client" route (report §6b).
//
// Loads a browser-based call app and injects inject.js at document start, so the app's own
// WebRTC carries Harmonium's audio and Harmonium-encrypted Opus frames. No modem, no Shizuku,
// no root — just a WebView and a JS bridge. This is the lowest-latency route for any app whose
// web client you can host.
//
// Status: SKELETON (written from the working browser PoC; not yet built against a device).
// Needs: androidx.webkit (WebViewCompat) for addDocumentStartJavaScript on API 24+ via the
// WebView provider. Target a call-app web URL you are allowed to automate.
//
// build.gradle: implementation("androidx.webkit:webkit:1.12.1")

import android.annotation.SuppressLint
import android.os.Bundle
import android.util.Base64
import android.util.Log
import android.webkit.JavascriptInterface
import android.webkit.PermissionRequest
import android.webkit.WebChromeClient
import android.webkit.WebView
import androidx.appcompat.app.AppCompatActivity
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import java.util.concurrent.ConcurrentLinkedQueue

class MainActivity : AppCompatActivity() {

    // The call app's web client. Must be one that uses getUserMedia + WebRTC in the page.
    private val targetUrl = "https://web.whatsapp.com/" // or the Discord web app

    /** Native side pushes 20 ms Int16 PCM blocks the modem decoded from the peer. */
    private val decodedPcm = ConcurrentLinkedQueue<ByteArray>()
    fun onDecodedPcm(block: ByteArray) = decodedPcm.offer(block)

    /** The AES-GCM session key from harmonium-keys (hex). Replace with the real exchange. */
    private fun sessionKeyHex(): String = HarmoniumNative.sessionKeyHex()

    inner class Bridge {
        @JavascriptInterface fun getSessionKeyHex(): String = sessionKeyHex()
        @JavascriptInterface fun pullPcmBase64(): String {
            val b = decodedPcm.poll() ?: return ""
            return Base64.encodeToString(b, Base64.NO_WRAP)
        }
        @JavascriptInterface fun log(m: String) = Log.i("Harmonium", m)
    }

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val web = WebView(this)
        setContentView(web)
        web.settings.javaScriptEnabled = true
        web.settings.mediaPlaybackRequiresUserGesture = false
        web.addJavascriptInterface(Bridge(), "AndroidHarmonium")

        // Grant the page mic access (we hand it our synthetic stream, but it still asks).
        web.webChromeClient = object : WebChromeClient() {
            override fun onPermissionRequest(req: PermissionRequest) =
                req.grant(req.resources)
        }

        // Inject BEFORE the app's scripts run, on every matching origin.
        val js = assets.open("inject.js").bufferedReader().use { it.readText() }
        if (WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
            WebViewCompat.addDocumentStartJavaScript(web, js, setOf("*"))
        } else {
            Log.w("Harmonium", "DOCUMENT_START_SCRIPT unsupported; update Android System WebView")
        }

        web.loadUrl(targetUrl)
    }
}

/** Stand-in for the JNI surface over the pure-Rust crates (harmonium-keys/-link/-modem). */
object HarmoniumNative {
    external fun sessionKeyHex(): String
    // external fun startSession(...), external fun feedPeerModemAudio(...), etc.
    init { System.loadLibrary("harmonium_jni") }
}
