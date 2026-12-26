package ru.pocketpc.remote

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.io.IOException
import java.net.InetAddress
import java.net.Proxy
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import javax.net.ssl.HttpsURLConnection

class WifiUnavailable:IOException()
internal fun <N,T> onSelectedLan(select:()->N,unmetered:(N)->Boolean?,consent:Boolean?,open:(N)->T):T {
    val selected=select() // Check and open the same Network, never the default or a second lookup.
    if(consent!=null)GlobalRelease.requireDownloadNetwork(unmetered(selected)!=true,consent)
    return open(selected)
}
fun localApi(context:Context,pair:Pairing):RemoteApi {
    val cm=context.getSystemService(ConnectivityManager::class.java)
    // Numeric address was already validated as RFC1918; never invoke DNS for a hostname.
    val ip=InetAddress.getByAddress(pair.host.split('.').map{it.toInt().toByte()}.toByteArray())
    return RemoteApi(pair,BoundRoute{url,consent->onSelectedLan({
        if(pair.canReconnect){
            val selected=ReconnectLan.select(context,pair)?.takeIf{it.allowsCandidate(context,pair.host)}?:throw WifiUnavailable()
            selected.network
        }else cm.allNetworks.firstOrNull{net->
            val caps=cm.getNetworkCapabilities(net)
            caps?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)==true && !caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                && cm.getLinkProperties(net)?.routes?.any{r-> r.destination.prefixLength>0 && r.destination.contains(ip) && r.gateway?.isAnyLocalAddress!=false }==true
        } ?: throw WifiUnavailable()
    },{net->cm.getNetworkCapabilities(net)?.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)},consent){net->net.openConnection(url,Proxy.NO_PROXY) as HttpsURLConnection}})
}
class Vault(private val context:Context) {
    private val prefs by lazy { context.getSharedPreferences("private_pair",Context.MODE_PRIVATE) }
    private val alias="ru.pocketpc.remote.pair.v1"
    private fun key():SecretKey {
        val ks=KeyStore.getInstance("AndroidKeyStore").apply{load(null)}
        (ks.getKey(alias,null) as? SecretKey)?.let{return it}
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES,"AndroidKeyStore").apply{
            init(KeyGenParameterSpec.Builder(alias,KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build())
        }.generateKey()
    }
    fun save(text:String) {
        val c=Cipher.getInstance("AES/GCM/NoPadding"); c.init(Cipher.ENCRYPT_MODE,key())
        val data=c.doFinal(text.toByteArray(Charsets.UTF_8)); val enc=Base64.encodeToString(c.iv+data,Base64.NO_WRAP)
        check(prefs.edit().putString("sealed",enc).commit()){"Не удалось сохранить пару."}
    }
    fun load():String? {
        val e=prefs.getString("sealed",null)?:return null; val bytes=Base64.decode(e,Base64.NO_WRAP)
        check(bytes.size>28)
        val c=Cipher.getInstance("AES/GCM/NoPadding"); c.init(Cipher.DECRYPT_MODE,key(),GCMParameterSpec(128,bytes.copyOfRange(0,12)))
        return String(c.doFinal(bytes,12,bytes.size-12),Charsets.UTF_8)
    }
    fun clear(){check(prefs.edit().clear().commit()); val k=KeyStore.getInstance("AndroidKeyStore").apply{load(null)}; if(k.containsAlias(alias))k.deleteEntry(alias)}
}
