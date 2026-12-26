package ru.pocketpc.remote

import org.json.JSONObject
import java.net.URI
import java.net.URL
import java.nio.charset.StandardCharsets
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.Base64
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SSLContext
import javax.net.ssl.TrustManager
import javax.net.ssl.X509TrustManager

// Deliberately not a data class: never include bearer credentials in a generated toString.
class Pairing private constructor(val origin: String, val host: String, val pin: String, val token: String,
    val wakeMac:String?=null, val wakeBroadcast:String?=null, val wakeManual:Boolean=false, val spkiSha256:String?=null) {
    internal val canReconnect get()=spkiSha256!=null && origin=="https://$host:47823"
    internal fun relocated(address:String):Pairing {
        require(canReconnect && isPrivateIPv4(address))
        return Pairing("https://$address:47823",address,pin,token,wakeMac,wakeBroadcast,wakeManual,spkiSha256)
    }
    fun withWake(mac:String?,broadcast:String?,manual:Boolean=false):Pairing {
        val m=Wake.macOrNull(mac)
        return Pairing(origin,host,pin,token,m,if(m!=null)broadcast?.takeIf{isPrivateIPv4(it)}else null,m!=null&&manual,spkiSha256)
    }
    fun invitation():String {
        val j=JSONObject().put("url",origin).put("sha256",pin).put("token",token)
        if(spkiSha256!=null)j.put("spki_sha256",spkiSha256)
        if(wakeMac!=null){j.put("wake_mac",wakeMac);j.put("wake_broadcast",wakeBroadcast);if(wakeManual)j.put("wake_manual",true)}
        return "pcr1:"+Base64.getUrlEncoder().withoutPadding().encodeToString(j.toString().toByteArray(StandardCharsets.UTF_8))
    }
    companion object {
        private val hex=Regex("[0-9a-f]{64}")
        fun parse(input: String): Pairing {
            val text=input.trim()
            require(text.length in 20..2000 && text.startsWith("pcr1:")) {"Нужен код pcr1: из программы на ПК."}
            val encoded=text.substring(5)
            require(encoded.matches(Regex("[A-Za-z0-9_-]+"))) {"Неверная кодировка приглашения."}
            val obj=try { JSONObject(String(Base64.getUrlDecoder().decode(encoded), StandardCharsets.UTF_8)) }
                catch (_:Exception){throw IllegalArgumentException("Код неполный или повреждён.")}
            val raw=obj.optString("url"); val u=try{URI(raw)}catch(_:Exception){throw IllegalArgumentException("Неверный адрес ПК.")}
            val h=u.host?:""
            require(u.scheme=="https" && u.port in 1..65535 && raw=="https://"+h+":"+u.port && isPrivateIPv4(h)) {"Разрешён только локальный IPv4-адрес ПК по HTTPS."}
            val pin=obj.optString("sha256"); val token=obj.optString("token")
            require(hex.matches(pin) && hex.matches(token)) {"В коде нет действительных данных сопряжения."}
            val spki=if(obj.has("spki_sha256")) {
                val value=obj.opt("spki_sha256") as? String
                require(value!=null && hex.matches(value)){"Недействительный ключ сопряжения."}
                value
            } else null
            return Pairing(raw,h,pin,token,spkiSha256=spki).withWake(obj.optString("wake_mac"), obj.optString("wake_broadcast"), obj.optBoolean("wake_manual",false))
        }
        fun isPrivateIPv4(host:String):Boolean {
            val p=host.split('.'); if(p.size!=4 || p.any{ !it.matches(Regex("0|[1-9][0-9]{0,2}")) })return false
            val v=p.map{it.toInt()}; if(v.any{it>255})return false
            return v[0]==10 || (v[0]==172 && v[1] in 16..31) || (v[0]==192 && v[1]==168)
        }
    }
}

class HttpFailure(val status:Int,val reason:String?=null):Exception()
// The LAN server certificate is self-signed: v1 invitations pin the exact leaf DER.
// Invitations with spki_sha256 pin the stable public key; the current exact IP SAN is still mandatory.
// Validate time and the paired IP SAN as well. This class is never used for the public feed.
// Regression: ProtocolTest.requiresExactPinnedLeafAndExactIpSan and the loopback pairing test.
@android.annotation.SuppressLint("CustomX509TrustManager")
class PinTrust(private val p:Pairing):X509TrustManager {
    override fun getAcceptedIssuers():Array<X509Certificate> = emptyArray()
    override fun checkClientTrusted(chain:Array<out X509Certificate>?,authType:String?){throw CertificateException("Client certificate not supported")}
    override fun checkServerTrusted(chain:Array<out X509Certificate>?,authType:String?){
        val leaf=chain?.firstOrNull() ?: throw CertificateException("Missing certificate")
        leaf.checkValidity()
        val pin=p.spkiSha256?:p.pin
        val want=ByteArray(32){i -> pin.substring(i*2,i*2+2).toInt(16).toByte()}
        val encoded=if(p.spkiSha256!=null)leaf.publicKey.encoded else leaf.encoded
        if(!MessageDigest.isEqual(want,MessageDigest.getInstance("SHA-256").digest(encoded)))
            throw CertificateException("Certificate does not match pairing")
        // A pin alone is not sufficient: the exact private IPv4 must be in the certificate's IP SAN.
        if(leaf.subjectAlternativeNames?.any{it.size>=2 && it[0]==7 && it[1]==p.host}!=true)
            throw CertificateException("Incorrect IP SAN")
    }
}

internal fun interface BoundRoute { fun open(url:URL,downloadConsent:Boolean?):HttpsURLConnection }
class RemoteApi internal constructor(private val p:Pairing, private val route:BoundRoute) {
    internal constructor(p:Pairing,open:(URL)->HttpsURLConnection):this(p,BoundRoute{url,_->open(url)})
    private val ssl=SSLContext.getInstance("TLS").apply{init(null,arrayOf<TrustManager>(PinTrust(p)),null)}
    fun status()=call("/api/status",null)
    internal fun artwork(expected:String):ByteArray? {
        require(NowPlaying.digestPattern.matches(expected))
        val response=call("/api/media/artwork",null)
        val current=response.opt("artwork_id") as? String
        // Status and art are separate requests; the player may have changed tracks in between.
        if(current!=null && current!=expected && NowPlaying.digestPattern.matches(current))throw HttpFailure(409)
        return ArtworkData.verified(response,expected)
    }
    fun volume(value:Int)=call("/api/volume",JSONObject().put("percent", value.coerceIn(0,100)))
    fun mute(value:Boolean)=call("/api/volume",JSONObject().put("muted",value))
    fun media(action:String):JSONObject {
        require(action=="previous" || action=="play_pause" || action=="next")
        return call("/api/media",JSONObject().put("action",action))
    }
    fun displayOff()=quickPost("/api/display/off",JSONObject())
    fun launchApp(id:String):JSONObject {
        require(QuickApps.validId(id))
        return quickPost("/api/launch",JSONObject().put("id",id))
    }
    private fun quickPost(path:String,body:JSONObject):JSONObject {
        // A 2xx response without a typed positive acknowledgement does not prove execution.
        val result=try{call(path,body)}catch(e:org.json.JSONException){
            throw HttpFailure(503,"action_unconfirmed")
        }catch(e:HttpFailure){
            if(e.status in 200..299)throw HttpFailure(503,"action_unconfirmed")
            throw e
        }
        if(result.opt("ok")!=true)throw HttpFailure(503,"action_unconfirmed")
        return result
    }
    fun cancelTimer()=call("/api/timer/cancel",JSONObject())
    private fun powerRequest(action:String,delaySeconds:Int?):JSONObject {
        require(ControlStatus.actionAllowed(action) && ControlStatus.validDelay(action,delaySeconds))
        return JSONObject().put("action",action).apply { if(delaySeconds!=null)put("delay_seconds",delaySeconds) }
    }
    fun prepare(action:String,delaySeconds:Int?=null):String =
        call("/api/action/prepare",powerRequest(action,delaySeconds)).getString("challenge").also{require(it.matches(Regex("[a-f0-9]{48,128}")))}
    fun confirm(action:String,challenge:String,delaySeconds:Int?=null):JSONObject {
        require(challenge.matches(Regex("[a-f0-9]{48,128}")))
        return call("/api/action/confirm",powerRequest(action,delaySeconds).put("challenge",challenge))
    }
    fun updateInfo():UpdateInfo=UpdateInfo.parse(call("/api/update/android",null))
    // Fetch only this fixed endpoint from the already paired, pinned origin. No arbitrary download URLs.
    fun downloadUpdate(info:UpdateInfo,dest:java.io.File,allowMetered:Boolean=false) {
        val conn=route.open(URL(p.origin+"/api/update/android/apk"),allowMetered)
        try{
            conn.sslSocketFactory=ssl.socketFactory; conn.instanceFollowRedirects=false;conn.useCaches=false
            conn.connectTimeout=4000; conn.readTimeout=16000; conn.requestMethod="GET"
            conn.setRequestProperty("Accept","application/vnd.android.package-archive");conn.setRequestProperty("Accept-Encoding","identity")
            conn.setRequestProperty("Authorization","Bearer "+p.token)
            if(conn.responseCode!=200)throw HttpFailure(conn.responseCode)
            require(conn.contentEncoding==null || conn.contentEncoding.equals("identity",true))
            val len=conn.contentLengthLong
            require(len<0L || len==info.size)
            conn.inputStream.use{input-> dest.outputStream().use{output->info.copyAndVerify(input,output)}}
        }catch(e:Exception){dest.delete();throw e}finally{conn.disconnect()}
    }
    private fun call(path:String, body:JSONObject?):JSONObject{
        val conn=route.open(URL(p.origin+path),null)
        try {
            conn.sslSocketFactory=ssl.socketFactory // Hostname verification remains enabled.
            conn.instanceFollowRedirects=false
            conn.useCaches=false
            conn.connectTimeout=3200; conn.readTimeout=4200
            conn.requestMethod=if(body==null)"GET" else "POST"
            conn.setRequestProperty("Accept","application/json")
            conn.setRequestProperty("Authorization","Bearer "+p.token)
            if(body!=null){ val bytes=body.toString().toByteArray(StandardCharsets.UTF_8)
                conn.doOutput=true; conn.setRequestProperty("Content-Type","application/json")
                conn.setFixedLengthStreamingMode(bytes.size); conn.outputStream.use{it.write(bytes)} }
            val code=conn.responseCode
            if(code !in 200..299){
                val reason=if(code==503 || code==409 || code==404)runCatching{conn.errorStream?.use{input->
                    val out=java.io.ByteArrayOutputStream();val buf=ByteArray(512)
                    while(true){val n=input.read(buf);if(n<0)break;if(out.size()+n>2048)return@use null;out.write(buf,0,n)}
                    JSONObject(out.toString("UTF-8")).optString("error").takeIf{it in setOf("unknown_app","app_changed","control_busy","action_unconfirmed","network_changed","network_unavailable","timer_active","timer_not_active","timer_unavailable","media_unavailable","invalid_or_expired_challenge")}
                }}.getOrNull() else null
                throw HttpFailure(code,reason)
            }
            val out=java.io.ByteArrayOutputStream()
            conn.inputStream.use{input-> val buf=ByteArray(4096)
                while(true){val n=input.read(buf); if(n<0)break; if(out.size()+n>65536)throw java.io.IOException("Oversized response"); out.write(buf,0,n)} }
            return JSONObject(String(out.toByteArray(),StandardCharsets.UTF_8)).also{if(!it.optBoolean("ok",false))throw HttpFailure(code)}
        }finally{conn.disconnect()}
    }
}
