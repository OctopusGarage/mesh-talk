package org.octopusgarage.meshtalk

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.Looper

// Owned only while the user has enabled discovery in an unlocked foreground
// session. The network need not be Android's default or have internet access.
internal class WifiDiscovery(
    context: Context,
    private val onChanged: (Boolean) -> Unit,
) : AutoCloseable {
    private val manager = context.getSystemService(ConnectivityManager::class.java)
    private val multicast = context.getSystemService(WifiManager::class.java)
        .createMulticastLock("MeshTalk:Nearby").apply { setReferenceCounted(false) }
    private var registered = false
    private val links = mutableMapOf<Network, Pair<String?, Set<String>>>()
    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
            if (!registered) return
            val link = properties.interfaceName to properties.linkAddresses.map { it.toString() }.toSet()
            if (links.put(network, link) != link) update()
        }

        override fun onLost(network: Network) {
            if (registered && links.remove(network) != null) update()
        }
    }

    fun start() {
        if (registered) return
        val request = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .build()
        manager.registerNetworkCallback(request, callback, Handler(Looper.getMainLooper()))
        registered = true
    }

    private fun update() {
        val active = links.values.any { it.second.isNotEmpty() }
        if (!active && multicast.isHeld) multicast.release()
        onChanged(active)
    }

    fun acquire() {
        if (registered && !multicast.isHeld) multicast.acquire()
    }

    override fun close() {
        if (!registered) return
        registered = false
        links.clear()
        try {
            manager.unregisterNetworkCallback(callback)
        } finally {
            if (multicast.isHeld) multicast.release()
        }
    }
}
