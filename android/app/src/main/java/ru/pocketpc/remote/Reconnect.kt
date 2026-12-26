package ru.pocketpc.remote

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.SystemClock
import org.json.JSONObject
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.SocketTimeoutException
import java.security.MessageDigest
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import javax.net.ssl.HttpsURLConnection

/** A beacon is a hint, NOT a new trust root. Its HMAC hides the high entropy bearer token. */
internal fun commitRecovered(valid:()->Boolean,save:()->Unit,revert:()->Unit):Boolean {
    if(!valid())return false
    save()
    if(valid())return true
    revert()
    return false
}

internal object ReconnectBeacon {
    const val PORT=47824
    const val MAX=160
    private val hex=Regex("[0-9a-f]{64}")
    private val nonce=Regex("[0-9a-f]{32}")
    private val seconds=Regex("[1-9][0-9]{0,11}")
    private fun decodeHex(s:String)=ByteArray(32){i->s.substring(i*2,i*2+2).toInt(16).toByte()}
    fun candidate(packet:ByteArray,length:Int,source:String,pair:Pairing,now:Long):String? {
        if(!pair.canReconnect || length !in 1..MAX || length>packet.size ||
            !Pairing.isPrivateIPv4(source) || source==pair.host || !hex.matches(pair.token) ||
            now !in 1..999999999999L)return null
        if((0 until length).any{packet[it].toInt() !in 32..126})return null
        val parts=String(packet,0,length,Charsets.US_ASCII).split('|')
        if(parts.size!=6 || parts[0]!="PCB1" || parts[1]!=source || parts[2]!="47823" ||
            !seconds.matches(parts[3]) || !nonce.matches(parts[4]) || !hex.matches(parts[5]))return null
        val time=parts[3].toLongOrNull()?:return null
        if(time !in (now-60)..(now+60))return null
        val signed=parts.take(5).joinToString("|").toByteArray(Charsets.US_ASCII)
        val mac=Mac.getInstance("HmacSHA256").apply{init(SecretKeySpec(decodeHex(pair.token),"HmacSHA256"))}
        return source.takeIf{MessageDigest.isEqual(mac.doFinal(signed),decodeHex(parts[5]))}
    }
}

/** Only another unicast host on the same directly attached private subnet is eligible. */
internal data class ReconnectSubnet(val source:String,val prefix:Int,val gateways:Set<String>) {
    fun allows(host:String)=host!=source && host !in gateways && containsHost(host)
    // The old lease may now belong to this phone; it is only a subnet anchor.
    fun containsHost(host:String):Boolean {
        if(prefix !in 16..30 || !Pairing.isPrivateIPv4(source) || !Pairing.isPrivateIPv4(host))return false
        fun number(ip:String)=ip.split('.').fold(0L){n,part->(n shl 8) or part.toLong()}
        val mask=(0xffffffffL shl (32-prefix)) and 0xffffffffL
        val net=number(source) and mask;val value=number(host)
        val end=net or (mask xor 0xffffffffL)
        return (value and mask)==net && value!=net && value!=end
    }
}

internal data class ReconnectLan(val network:Network,val subnet:ReconnectSubnet,val iface:String) {
    fun allowsCandidate(context:Context,source:String):Boolean {
        if(!subnet.allows(source))return false
        val cm=context.getSystemService(ConnectivityManager::class.java)
        val ip=InetAddress.getByAddress(source.split('.').map{it.toInt().toByte()}.toByteArray())
        val routes=cm.getLinkProperties(network)?.routes?.filter{it.destination.contains(ip)}?:return false
        val best=routes.maxOfOrNull{it.destination.prefixLength}?:return false
        return best>0 && routes.filter{it.destination.prefixLength==best}.all{it.gateway?.isAnyLocalAddress!=false}
    }
    companion object {
        fun select(context:Context,old:Pairing):ReconnectLan? {
            val cm=context.getSystemService(ConnectivityManager::class.java)
            val peer=InetAddress.getByAddress(old.host.split('.').map{it.toInt().toByte()}.toByteArray())
            return cm.allNetworks.flatMap{net->
                val caps=cm.getNetworkCapabilities(net)
                val lp=cm.getLinkProperties(net)
                if(caps?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)!=true ||
                    caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) || lp==null ||
                    lp.routes.none{r->r.destination.prefixLength>0 && r.destination.contains(peer) && r.gateway?.isAnyLocalAddress!=false})emptyList()
                else {
                    val gateways=lp.routes.mapNotNull{(it.gateway as? Inet4Address)?.hostAddress}.toSet()
                    lp.linkAddresses.mapNotNull{link->
                        val address=link.address as? Inet4Address?:return@mapNotNull null
                        val source=address.hostAddress?:return@mapNotNull null
                        val subnet=ReconnectSubnet(source,link.prefixLength,gateways)
                        val iface=lp.interfaceName?:return@mapNotNull null
                        ReconnectLan(net,subnet,iface).takeIf{subnet.containsHost(old.host)}
                    }
                }
            }.distinct().singleOrNull()
        }
    }
}

internal class RecoveredPc(val pair:Pairing,private val lan:ReconnectLan,val status:JSONObject) {
    fun stillOnLan(context:Context,old:Pairing):Boolean=ReconnectLan.select(context,old)==lan && lan.allowsCandidate(context,pair.host)
}

/** One bounded foreground round. Stop closes the UDP socket even while receive() is blocked. */
internal class ReconnectAttempt {
    private val gate=Any()
    @Volatile private var canceled=false
    private var socket:DatagramSocket?=null
    fun cancel(){synchronized(gate){canceled=true;socket?.close()}}
    fun find(context:Context,old:Pairing):RecoveredPc? {
        if(canceled || !old.canReconnect)return null
        val lan=ReconnectLan.select(context,old)?:return null
        fun current()=!canceled && ReconnectLan.select(context,old)==lan
        val deadline=SystemClock.elapsedRealtime()+6500L
        val candidate=DatagramSocket(null).use{udp->
            synchronized(gate){if(canceled)return null;socket=udp}
            try {
                lan.network.bindSocket(udp)
                // Directed broadcasts are received on a wildcard socket; the authenticated
                // source, selected Wi-Fi subnet and subsequent bound TLS are all rechecked.
                udp.bind(InetSocketAddress(ReconnectBeacon.PORT))
                udp.soTimeout=250
                val bytes=ByteArray(ReconnectBeacon.MAX+1)
                var accepted:String?=null
                var received=0
                var checkAt=0L
                while(!canceled && SystemClock.elapsedRealtime()<deadline && received<128 && accepted==null){
                    val clock=SystemClock.elapsedRealtime()
                    if(clock>=checkAt){if(!current())return null;checkAt=clock+250L}
                    val packet=DatagramPacket(bytes,bytes.size)
                    try{udp.receive(packet)}catch(_:SocketTimeoutException){continue}
                    received++
                    val source=(packet.address as? Inet4Address)?.hostAddress?:continue
                    if(!lan.subnet.allows(source))continue
                    accepted=ReconnectBeacon.candidate(bytes,packet.length,source,old,System.currentTimeMillis()/1000L)
                }
                accepted
            }finally{synchronized(gate){if(socket===udp)socket=null}}
        }?:return null
        if(!current())return null
        val moved=old.relocated(candidate)
        // The advertised endpoint is not trusted until a fresh TLS session proves the
        // paired key, verifies the candidate IP SAN, and returns authenticated status.
        // No other API operation is executed by discovery.
        val remote=RemoteApi(moved,BoundRoute{url,consent->
            if(!current() || !lan.allowsCandidate(context,moved.host) || consent!=null)throw WifiUnavailable()
            lan.network.openConnection(url,Proxy.NO_PROXY) as HttpsURLConnection
        })
        val status=remote.status()
        if(status.opt("ok")!=true)return null
        return RecoveredPc(moved,lan,status).takeIf{current() && it.stillOnLan(context,old)}
    }
}
