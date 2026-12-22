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
    fun copyAndVerify(input:InputStream,out:OutputStream){
        val hash=MessageDigest.getInstance("SHA-256");val buf=ByteArray(32768);var count=0L
        while(true){if(Thread.currentThread().isInterrupted)throw InterruptedIOException();val n=input.read(buf);if(n<0)break;if(n==0)continue;count+=n;require(count<=size && count<=MAX_APK)
            hash.update(buf,0,n);out.write(buf,0,n)}
        val expected=ByteArray(32){sha.substring(it*2,it*2+2).toInt(16).toByte()}
        require(count==size && MessageDigest.isEqual(expected,hash.digest())){"Размер или контрольная сумма не совпадают"}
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
    fun acquire(c:Context,api:RemoteApi,info:UpdateInfo):File=acquire(c,info){dest->api.downloadUpdate(info,dest)}
    @Synchronized fun acquire(c:Context,info:UpdateInfo,download:(File)->Unit):File{
        val folder=dir(c);require(folder.isDirectory||folder.mkdirs())
        val final=ready(c,info)
        if(final.isFile && final.length()==info.size){
            try{final.inputStream().use{ info.copyAndVerify(it,object:OutputStream(){override fun write(b:Int){};override fun write(b:ByteArray,off:Int,len:Int){}}) };validate(c,final,info);return final}
            catch(_:Exception){final.delete()}
        }
        // Keep only our own cached, content-addressed update artifacts.
        folder.listFiles()?.filter{it!=final && (it.name.matches(Regex("[0-9a-f]{64}\\.apk"))||it.name.endsWith(".part"))}?.forEach{it.delete()}
        val tmp=File.createTempFile("update-",".part",folder)
        try{download(tmp);validate(c,tmp,info);require(tmp.renameTo(final));return final}finally{tmp.delete()}
    }
    fun installer(c:Context,info:UpdateInfo):Intent {
        val file=ready(c,info);require(file.isFile && file.length()==info.size);validate(c,file,info)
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
