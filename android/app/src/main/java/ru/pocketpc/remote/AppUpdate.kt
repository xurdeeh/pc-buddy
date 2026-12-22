package ru.pocketpc.remote

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import org.json.JSONObject
import java.io.*
import java.security.MessageDigest

internal const val MAX_APK=64L*1024L*1024L
data class UpdateInfo(val version:String,val code:Long,val sha:String,val size:Long){
    companion object{
        val hex=Regex("[0-9a-f]{64}")
        fun parse(j:JSONObject):UpdateInfo{
            val v=j.getString("version"); val codeText=j.get("version_code").toString(); val sizeText=j.get("size").toString()
            require(v.matches(Regex("[0-9][0-9A-Za-z.+_-]{0,39}")) && codeText.matches(Regex("[1-9][0-9]{0,9}")) && sizeText.matches(Regex("[1-9][0-9]{0,8}")))
            val c=codeText.toLong();val s=sizeText.toLong();val h=j.getString("sha256")
            require(c in 1..Int.MAX_VALUE.toLong() && s in 1..MAX_APK && hex.matches(h))
            return UpdateInfo(v,c,h,s)
        }
    }
    fun json()=JSONObject().put("version",version).put("version_code",code).put("size",size).put("sha256",sha)
    fun copyAndVerify(input:InputStream,out:OutputStream){
        val hash=MessageDigest.getInstance("SHA-256");val buf=ByteArray(32768);var count=0L
        while(true){if(Thread.currentThread().isInterrupted)throw InterruptedIOException();val n=input.read(buf);if(n<0)break;if(n==0)continue;count+=n;require(count<=size && count<=MAX_APK)
            hash.update(buf,0,n);out.write(buf,0,n)}
        val expected=ByteArray(32){sha.substring(it*2,it*2+2).toInt(16).toByte()}
        require(count==size && MessageDigest.isEqual(expected,hash.digest())){"Размер или контрольная сумма не совпадают"}
    }
}
// Nullable results are authoritative only for the channel that reported them.
internal class UpdateOffers {
    private var lan:UpdateInfo?=null
    private var public:UpdateInfo?=null
    fun set(source:AppUpdate.Source,offer:UpdateInfo?){if(source==AppUpdate.Source.LAN)lan=offer else public=offer}
    val selected get()=if(lan!=null && (public==null || lan!!.code>=public!!.code))AppUpdate.Source.LAN to lan!! else public?.let{AppUpdate.Source.PUBLIC to it}
    val best get()=selected?.second
}
// The JobService and Activity run in the same application process. Keep the final in-memory
// authority check and explicit user handoff ordered with offer changes, not with network/disk IO.
internal object OfferStore {
    val gate=Any()
    data class Snapshot(val pub:UpdateInfo?,val lan:UpdateInfo?,val unchanged:()->Boolean) {
        val selected=UpdateOffers().apply{set(AppUpdate.Source.PUBLIC,pub);set(AppUpdate.Source.LAN,lan)}.selected
    }
    fun read(c:Context,pin:String?,publicEnabled:Boolean):Snapshot {
        val pub=c.getSharedPreferences("global_releases_v1",Context.MODE_PRIVATE)
        val loc=c.getSharedPreferences("update_checks",Context.MODE_PRIVATE)
        val key=pin?.let{"offer_"+it}
        fun raws()= (if(publicEnabled)pub.getString("pending",null) else null) to key?.let{loc.getString(it,null)}
        val values=synchronized(gate){raws()};val current=AppUpdate.currentCode(c)
        fun candidate(raw:String?)=raw?.let{runCatching{UpdateInfo.parse(JSONObject(it))}.getOrNull()}?.takeIf{it.code>current && AppUpdate.ready(c,it).isFile}
        return Snapshot(candidate(values.first),candidate(values.second)){raws()==values}
    }
}
internal object AppUpdate {
    @Suppress("DEPRECATION")
    fun currentCode(c:Context)=c.packageManager.getPackageInfo(c.packageName,0).longVersionCode
    fun dir(c:Context)=File(c.cacheDir,"verified-updates")
    fun ready(c:Context,info:UpdateInfo)=File(dir(c),info.sha+".apk")
    @Suppress("DEPRECATION")
    fun validate(c:Context,file:File,info:UpdateInfo){
        val pm=c.packageManager;val installed=pm.getPackageInfo(c.packageName,PackageManager.GET_SIGNING_CERTIFICATES)
        val candidate=pm.getPackageArchiveInfo(file.absolutePath,PackageManager.GET_SIGNING_CERTIFICATES)?:error("Не удалось прочитать APK")
        require(candidate.packageName==c.packageName && candidate.longVersionCode==info.code && candidate.longVersionCode>installed.longVersionCode && candidate.versionName==info.version)
        val old=installed.signingInfo?.apkContentsSigners?.toSet().orEmpty();val next=candidate.signingInfo?.apkContentsSigners?.toSet().orEmpty()
        require(old.isNotEmpty() && old==next){"APK подписан другим издателем"}
    }
    enum class Source { LAN, PUBLIC }
    private val cacheName=Regex("[0-9a-f]{64}\\.apk")
    private val sink=object:OutputStream(){override fun write(b:Int){};override fun write(b:ByteArray,off:Int,len:Int){}}
    private fun verified(c:Context,f:File,info:UpdateInfo){
        require(f.length()==info.size)
        f.inputStream().use{ info.copyAndVerify(it,sink) };validate(c,f,info)
    }
    fun acquire(c:Context,api:RemoteApi,info:UpdateInfo):File=acquire(c,info,Source.LAN){dest->api.downloadUpdate(info,dest)}
    @Synchronized fun acquire(c:Context,info:UpdateInfo,source:Source,download:(File)->Unit):File{
        val folder=dir(c);require(folder.isDirectory||folder.mkdirs())
        val final=ready(c,info)
        val valid=final.isFile && runCatching{verified(c,final,info)}.isSuccess
        if(!valid)stage(folder,final,{download(it)},{verified(c,it,info)})
        // Only claim the artifact after verification and same-directory atomic publication.
        val refs=c.getSharedPreferences("verified_update_slots_v1",Context.MODE_PRIVATE)
        val keep=Source.values().filter{it!=source}.mapNotNull{refs.getString(it.name,null)}.toMutableSet()
        keep+=final.name
        if(refs.edit().putString(source.name,final.name).commit()){
            // Retain one prior file as well (an installer may still hold a read grant).
            folder.listFiles()?.filter{cacheName.matches(it.name) && it.name !in keep}
                ?.sortedByDescending{it.lastModified()}?.drop(1)?.forEach{it.delete()}
            folder.listFiles()?.filter{it.name.startsWith("update-") && it.name.endsWith(".part")}?.forEach{it.delete()}
        }
        return final
    }
    internal fun stage(folder:File,final:File,download:(File)->Unit,verify:(File)->Unit){
        val tmp=File.createTempFile("update-",".part",folder)
        try{
            download(tmp);verify(tmp)
            java.nio.file.Files.move(tmp.toPath(),final.toPath(),java.nio.file.StandardCopyOption.ATOMIC_MOVE,java.nio.file.StandardCopyOption.REPLACE_EXISTING)
        }finally{tmp.delete()}
    }
    fun installer(c:Context,info:UpdateInfo):Intent {
        val file=ready(c,info);require(file.isFile);verified(c,file,info)
        val uri=Uri.Builder().scheme("content").authority(c.packageName+".updates").appendPath(file.name).build()
        return Intent(Intent.ACTION_VIEW).setDataAndType(uri,"application/vnd.android.package-archive").addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }
}
// Only a read grant to a single content-addressed, app-private APK is ever issued.
// No exported provider, user-controlled file paths, write operations, or generic filesystem serving.
class VerifiedUpdateProvider:ContentProvider(){
    override fun onCreate()=true
    private fun resolve(uri:Uri):File {
        val c=context?:error("Нет контекста");val name=uri.lastPathSegment?:throw FileNotFoundException()
        if(uri.authority!=c.packageName+".updates" || uri.pathSegments.size!=1 || !name.matches(Regex("[0-9a-f]{64}\\.apk")))throw FileNotFoundException()
        val f=File(AppUpdate.dir(c),name);if(!f.isFile)throw FileNotFoundException();return f
    }
    override fun getType(uri:Uri):String{resolve(uri);return "application/vnd.android.package-archive"}
    override fun openFile(uri:Uri,mode:String):ParcelFileDescriptor {if(mode!="r")throw SecurityException("Только чтение");return ParcelFileDescriptor.open(resolve(uri),ParcelFileDescriptor.MODE_READ_ONLY)}
    override fun query(uri:Uri,projection:Array<out String>?,selection:String?,selectionArgs:Array<out String>?,sortOrder:String?):Cursor{
        val f=resolve(uri);val cols=projection?.filter{it==OpenableColumns.DISPLAY_NAME||it==OpenableColumns.SIZE}?.toTypedArray()?:arrayOf(OpenableColumns.DISPLAY_NAME,OpenableColumns.SIZE)
        return MatrixCursor(cols).apply{val row=newRow();for(k in cols)row.add(if(k==OpenableColumns.SIZE)f.length() else "PC-Buddy-update.apk")}
    }
    override fun insert(uri:Uri,values:ContentValues?):Uri?=throw UnsupportedOperationException()
    override fun update(uri:Uri,values:ContentValues?,selection:String?,selectionArgs:Array<out String>?):Int=throw UnsupportedOperationException()
    override fun delete(uri:Uri,selection:String?,selectionArgs:Array<out String>?):Int=throw UnsupportedOperationException()
}
