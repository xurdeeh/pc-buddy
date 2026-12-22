package ru.pocketpc.remote

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress

class WrongWakeSubnet:java.io.IOException()
private fun literal(ip:String)=InetAddress.getByAddress(ip.split('.').map{it.toInt().toByte()}.toByteArray())

/** Select just one directly attached physical Wi-Fi subnet for the previously paired PC. */
fun sendWake(context:Context,pair:Pairing) {
    val hw=pair.wakeMac?:throw IllegalArgumentException("Ethernet MAC is missing")
    val cm=context.getSystemService(ConnectivityManager::class.java)
    val peer=literal(pair.host)
    val routes=cm.allNetworks.flatMap{net->
        val caps=cm.getNetworkCapabilities(net)
        val lp=cm.getLinkProperties(net)
        if(caps?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)!=true || caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) || lp==null ||
            lp.routes.none{r->r.destination.prefixLength>0 && r.destination.contains(peer) && r.gateway?.isAnyLocalAddress!=false})emptyList()
        else lp.linkAddresses.mapNotNull{link->
            val source=link.address as? Inet4Address ?: return@mapNotNull null
            val b=Wake.broadcast(source.hostAddress?:"",link.prefixLength,pair.host) ?: return@mapNotNull null
            Triple(net,source,b)
        }
    }.distinct()
    if(routes.isEmpty())throw WifiUnavailable()
    val eligible=routes.filter{Wake.matchesExpected(it.third,pair.wakeBroadcast)}
    if(eligible.size!=1)throw WrongWakeSubnet()
    val(net,source,broadcast)=eligible.single()
    val bytes=Wake.packet(hw)
    DatagramSocket(null).use{socket->
        net.bindSocket(socket)
        socket.bind(InetSocketAddress(source,0))
        socket.broadcast=true
        socket.send(DatagramPacket(bytes,bytes.size,literal(broadcast),Wake.PORT))
    }
}
