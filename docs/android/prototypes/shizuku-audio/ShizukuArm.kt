package org.harmonium.shizuku

// Arm Shizuku with NO router / NO hotspot after a one-time setup (report §5).
//
// The honest answer to "fake the Wi-Fi so it runs locally": you don't fake Wi-Fi. adbd listens
// on 127.0.0.1 whenever a TCP port is set, so after a ONE-TIME enable you connect to localhost
// forever with no network. This is the mechanism the thedjchi/Shizuku fork ships as "TCP mode".
//
// Status: SKELETON. The one-time step needs either USB once (`adb tcpip 5555`) or Wi-Fi once.
// After that this runs on every boot with no network.
//
// Needs WRITE_SECURE_SETTINGS (granted once via: adb shell pm grant <pkg> android.permission.WRITE_SECURE_SETTINGS).

import android.content.Context
import android.provider.Settings

object ShizukuArm {

    private const val PORT = 5555

    /**
     * One-time, done over USB from any computer (no router ever needed):
     *   adb tcpip 5555
     * This writes service.adb.tcp.port=5555; adbd re-listens on all interfaces incl. loopback.
     * Make it stick across reboots by also setting persist.adb.tcp.port (needs root OR do the
     * `adb tcpip` again after each boot over USB; or use the Wi-Fi-once path below).
     */
    fun oneTimeInstructions(): String = """
        Pick ONE, once:
        (a) USB, no network:   adb tcpip $PORT
        (b) Wi-Fi, once:       enable Wireless debugging in Developer options while on any Wi-Fi,
                               then this app flips adb_wifi_enabled and pins the port.
        After either, the phone accepts adb on 127.0.0.1:$PORT with no network.
    """.trimIndent()

    /** Flip the secure settings that enable adb-over-TCP locally. Needs WRITE_SECURE_SETTINGS. */
    fun enableLocalAdb(ctx: Context) {
        // adb_wifi_enabled is the modern (Android 11+) switch; adb_enabled keeps USB adb on.
        Settings.Global.putInt(ctx.contentResolver, "adb_enabled", 1)
        runCatching { Settings.Global.putInt(ctx.contentResolver, "adb_wifi_enabled", 1) }
    }

    /**
     * Connect Shizuku's embedded adb client to localhost and start the Shizuku server there.
     * Pseudocode around the fork's AdbStarter: once getAdbTcpPort() > 0, isWifiRequired() is
     * false and every start is a loopback connect — no router, no hotspot, no mDNS.
     */
    fun startOverLoopback(): String = """
        1. adbConnect("127.0.0.1", $PORT)            // loopback only
        2. shell: sh /path/to/start.sh               // launches the Shizuku server as uid shell
        3. AudioInjector now runs with shell privileges (MODIFY_AUDIO_ROUTING etc.)
        Reference: thedjchi/Shizuku AdbStarter.kt (TCP mode), EnvironmentUtils.isWifiRequired().
    """.trimIndent()

    // CAVEAT (report §5): Google floated restricting adbd to wlan0 (dropping loopback) after
    // CVE-2026-0073. Not shipped as of 2026-12. If it ships, only USB-tethered start or root
    // survives on that release. Track it.
}
