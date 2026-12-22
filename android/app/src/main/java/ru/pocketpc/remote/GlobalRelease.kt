package ru.pocketpc.remote

import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import org.json.JSONObject
import java.io.*
import java.math.BigInteger
import java.net.URI
import java.security.AlgorithmParameters
import java.security.KeyFactory
import java.security.Signature
import java.security.spec.*
import java.util.Base64
import java.util.Locale
import java.util.concurrent.TimeUnit
import javax.net.ssl.HttpsURLConnection

// The release and local pairing paths must stay completely separate. No PIN, bearer, invite or PC address here.
internal object Publisher {
    private val semver=Regex("(0|[1-9][0-9]{0,8})\\.(0|[1-9][0-9]{0,8})\\.(0|[1-9][0-9]{0,8})")
    fun info(envelope:ByteArray,keyHex:String):UpdateInfo{
        require(envelope.size in 1..8192 && keyHex.matches(Regex("04[0-9a-f]{128}")))
        val e=JSONObject(String(envelope,Charsets.UTF_8));require(e.keys().asSequence().toSet()==setOf("payload","signature"))
        val decoder=Base64.getDecoder();val payload=decoder.decode(e.getString("payload"));val raw=decoder.decode(e.getString("signature"))
        require(payload.isNotEmpty() && raw.size==64)
        val spec=AlgorithmParameters.getInstance("EC").apply{init(ECGenParameterSpec("secp256r1"))}.getParameterSpec(ECParameterSpec::class.java)
        val point=ECPoint(BigInteger(keyHex.substring(2,66),16),BigInteger(keyHex.substring(66),16))
        val key=KeyFactory.getInstance("EC").generatePublic(ECPublicKeySpec(point,spec))
        // Manifest signer emits P1363 (r||s). Android's standard SHA256withECDSA provider consumes DER.
        fun integer(part:ByteArray):ByteArray{val value=BigInteger(1,part);require(value.signum()>0 && value<spec.order);val b=value.toByteArray();return byteArrayOf(2,b.size.toByte())+b}
        val rs=integer(raw.copyOfRange(0,32))+integer(raw.copyOfRange(32,64));val signature=byteArrayOf(0x30,rs.size.toByte())+rs
        require(Signature.getInstance("SHA256withECDSA").run{initVerify(key);update(payload);verify(signature)}){"Подпись релиза не подтверждена"}
        val m=JSONObject(String(payload,Charsets.UTF_8))
        require(m.keys().asSequence().toSet()==setOf("schema","product","version","version_code","android","windows"))
        require(m.get("schema").toString()=="1" && m.getString("product")=="pocket-pc-remote" && m.getString("version").matches(semver))
        fun part(k:String):UpdateInfo{val b=m.getJSONObject(k);require(b.keys().asSequence().toSet()==setOf("size","sha256"))
            return UpdateInfo.parse(JSONObject().put("version",m.getString("version")).put("version_code",m.get("version_code")).put("size",b.get("size")).put("sha256",b.getString("sha256")))}
        part("windows");return part("android")
    }
}
internal class PublicFeed(base:String,private val key:String,private val dial:(URI)->HttpsURLConnection={it.toURL().openConnection() as HttpsURLConnection}) {
    private val root=URI(base).also{
        require(it.scheme=="https" && it.host!=null && it.host.contains('.') && it.rawUserInfo==null && it.port in listOf(-1,443) && it.query==null && it.fragment==null && it.path.endsWith('/') && it.normalize()==it)
    }
    private val github=root.host.equals("github.com",true)
    private val repo=if(github){
        val m=Regex("/([A-Za-z0-9._-]+)/([A-Za-z0-9._-]+)/releases/latest/download/").matchEntire(root.rawPath)?:throw IllegalArgumentException("Адрес GitHub Releases")
        "/"+m.groupValues[1]+"/"+m.groupValues[2]+"/releases/"
    }else ""
    private fun allowed(u:URI,name:String):Boolean {
        if(u.scheme!="https" || u.host==null || u.rawUserInfo!=null || u.fragment!=null || u.port !in listOf(-1,443))return false
        val path=u.rawPath?:return false
        if(u.normalize()!=u || path.contains('%') || path.contains(92.toChar()))return false
        val h=u.host.lowercase(Locale.ROOT)
        if(github){
            if(h in setOf("release-assets.githubusercontent.com","objects.githubusercontent.com"))return true
            if(h!="github.com")return false
            if(path==root.rawPath+name)return true
            if(!path.startsWith(repo+"download/"))return false
            val tail=path.removePrefix(repo+"download/").split('/')
            return tail.size==2 && tail[0].matches(Regex("[A-Za-z0-9._+-]{1,128}")) && tail[1]==name
        }
        return h==root.host.lowercase(Locale.ROOT) && path==root.rawPath+name
    }
    private fun <T> read(name:String,max:Long,fn:(InputStream,Long)->T):T {
        require(name=="latest.json" || name.matches(Regex("[0-9a-f]{64}\\.apk")))
        var url=root.resolve(name);val deadline=System.nanoTime()+TimeUnit.MINUTES.toNanos(4)
        repeat(5){
            require(allowed(url,name));val c=dial(url)
            try{
                c.instanceFollowRedirects=false;c.useCaches=false;c.connectTimeout=5000;c.readTimeout=16000;c.requestMethod="GET"
                c.setRequestProperty("Accept-Encoding","identity");c.setRequestProperty("Accept",if(name=="latest.json")"application/json" else "application/octet-stream");c.setRequestProperty("User-Agent","PC-Buddy-Android")
                val status=c.responseCode
                if(status in listOf(301,302,303,307,308)){val location=c.getHeaderField("Location")?:throw IOException("Пустое перенаправление");val target=URI(location);require(target.rawPath.orEmpty().split('/').none{it=="."||it==".."} && !target.rawPath.orEmpty().contains('%'));url=url.resolve(target);return@repeat}
                if(status!=200)throw HttpFailure(status); val n=c.contentLengthLong
                require(n<=max && (c.contentEncoding==null || c.contentEncoding.equals("identity",true)))
                val stream=object:FilterInputStream(c.inputStream){var seen=0L
                    override fun read(b:ByteArray,off:Int,len:Int):Int{
                        if(Thread.currentThread().isInterrupted || System.nanoTime()>deadline)throw InterruptedIOException()
                        val k=super.read(b,off,len);if(k>0){seen+=k;require(seen<=max)};return k
                    }}
                return stream.use{fn(it,n)}
            }finally{c.disconnect()}
        }
        throw IOException("Слишком много перенаправлений")
    }
    fun latest():UpdateInfo?=try{read("latest.json",8192){s,_->Publisher.info(s.readBytes(),key)}}catch(e:HttpFailure){if(e.status==404)null else throw e}
    fun download(info:UpdateInfo,dest:File)=read(info.sha+".apk",info.size){input,n->require(n<0 || n==info.size);dest.outputStream().use{out->info.copyAndVerify(input,out)}}
}
internal object GlobalRelease {
    const val JOB=482731;private const val DAY=86400000L
    fun base(c:Context)=c.getString(R.string.pc_buddy_release_base).trim()
    fun configured(c:Context)=base(c).let{it.isNotEmpty() && it!="disabled"}
    private fun prefs(c:Context)=c.getSharedPreferences("global_releases_v1",Context.MODE_PRIVATE)
    fun cached(c:Context):UpdateInfo?=runCatching{if(!configured(c))return null;val str=prefs(c).getString("pending",null)?:return null;val info=UpdateInfo.parse(JSONObject(str))
        info.takeIf{it.code>AppUpdate.currentCode(c)&&AppUpdate.ready(c,it).isFile}
    }.getOrNull()
    @Synchronized fun check(c:Context,force:Boolean,allowMetered:Boolean=false):UpdateInfo?{
        if(!configured(c))return null
        val p=prefs(c);val now=System.currentTimeMillis()
        if(!force && (now-p.getLong("last",0L)) in 0 until DAY)return cached(c)
        val key=c.getString(R.string.pc_buddy_release_point)
        val feed=PublicFeed(base(c),key);val info=feed.latest();val found=info?.takeIf{it.code>AppUpdate.currentCode(c)}
        if(found!=null){
            if(!AppUpdate.ready(c,found).isFile)requireDownloadNetwork(metered(c),allowMetered)
            AppUpdate.acquire(c,found,AppUpdate.Source.PUBLIC){f->
                requireDownloadNetwork(metered(c),allowMetered)
                feed.download(found,f)
            }
        }
        saveOffer(p,found,now)
        return found
    }
    internal fun saveOffer(p:android.content.SharedPreferences,offer:UpdateInfo?,now:Long){
        synchronized(OfferStore.gate){p.edit().putString("pending",offer?.json()?.toString()).putLong("last",now).apply()}
    }
    class MeteredDownloadDeferred:IOException()
    fun requireDownloadNetwork(metered:Boolean,consent:Boolean){if(metered && !consent)throw MeteredDownloadDeferred()}
    fun metered(c:Context)=c.getSystemService(android.net.ConnectivityManager::class.java)?.isActiveNetworkMetered!=false
    fun schedule(c:Context){
        if(!configured(c)){c.getSystemService(JobScheduler::class.java).cancel(JOB);return}
        val jobs=c.getSystemService(JobScheduler::class.java);if(jobs.getPendingJob(JOB)!=null)return
        jobs.schedule(JobInfo.Builder(JOB,ComponentName(c,ReleaseCheckJob::class.java)).setRequiredNetworkType(JobInfo.NETWORK_TYPE_UNMETERED)
            .setPeriodic(DAY).setPersisted(true).build())
    }
}
// No resident process. Android chooses when this periodic unmetered-network job runs. Never installs in background.
class ReleaseCheckJob:JobService(){
    private var task:Thread?=null
    override fun onStartJob(p:JobParameters):Boolean{
        val thread=Thread{val self=Thread.currentThread();val retry=runCatching{GlobalRelease.check(applicationContext,false)}.isFailure
            android.os.Handler(mainLooper).post{if(task===self){task=null;jobFinished(p,retry)}}}
        task=thread;thread.start();return true
    }
    override fun onStopJob(p:JobParameters):Boolean{task?.interrupt();task=null;return true}

}
