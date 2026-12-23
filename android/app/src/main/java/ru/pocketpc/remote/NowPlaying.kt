package ru.pocketpc.remote

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import org.json.JSONObject
import java.security.MessageDigest
import java.util.Base64

internal data class NowPlaying(val title:String,val artist:String,val state:String,val artworkId:String?) {
    companion object {
        internal val digestPattern=Regex("[0-9a-f]{64}")
        private val states=setOf("playing","paused","stopped","unknown")
        private fun label(raw:Any?):String {
            if(raw !is String)return ""
            val out=StringBuilder();var index=0;var count=0
            while(index<raw.length && count<256){
                val cp=raw.codePointAt(index);index+=Character.charCount(cp)
                if(Character.isISOControl(cp) || cp in 0x202a..0x202e || cp in 0x2066..0x2069 ||
                    cp in 0xd800..0xdfff || cp==0x061c || cp==0x200e || cp==0x200f)continue
                out.appendCodePoint(if(cp==0x2028 || cp==0x2029)32 else cp);count++
            }
            return out.toString().trim()
        }
        fun from(status:JSONObject?):NowPlaying? {
            if(!ControlStatus.supports(status,"media"))return null
            val obj=status?.optJSONObject("now_playing")?:return null
            val title=label(obj.opt("title"));val artist=label(obj.opt("artist"))
            if(title.isEmpty() && artist.isEmpty())return null
            return NowPlaying(title,artist,(obj.opt("state") as? String)?.takeIf{it in states}?:"unknown",
                (obj.opt("artwork_id") as? String)?.takeIf{digestPattern.matches(it)})
        }
    }
}

/** No URL, file, persistent cache, or unbounded decoder input is accepted from a media session. */
internal object ArtworkData {
    private const val MAX=40*1024
    private val png=byteArrayOf(-119,80,78,71,13,10,26,10)
    fun verified(response:JSONObject,expected:String):ByteArray? {
        if(!NowPlaying.digestPattern.matches(expected) || response.opt("artwork_id")!=expected)return null
        val b64=response.opt("artwork_base64") as? String?:return null
        if(b64.length !in 4..((MAX+2)/3*4) || b64.length%4!=0)return null
        val bytes=try{Base64.getDecoder().decode(b64)}catch(_:IllegalArgumentException){return null}
        if(bytes.size !in 8..MAX || Base64.getEncoder().encodeToString(bytes)!=b64)return null
        val pngSig=png.indices.all{bytes[it]==png[it]}
        val jpgSig=bytes[0]==(-1).toByte() && bytes[1]==(-40).toByte() && bytes[2]==(-1).toByte()
        if(!pngSig && !jpgSig)return null
        val wanted=ByteArray(32){i->expected.substring(i*2,i*2+2).toInt(16).toByte()}
        return bytes.takeIf{MessageDigest.isEqual(wanted,MessageDigest.getInstance("SHA-256").digest(it))}
    }
    fun bitmap(bytes:ByteArray):Bitmap? {
        if(bytes.size !in 8..MAX)return null
        val bounds=BitmapFactory.Options().apply{inJustDecodeBounds=true;inScaled=false}
        BitmapFactory.decodeByteArray(bytes,0,bytes.size,bounds)
        if(bounds.outWidth !in 1..256 || bounds.outHeight !in 1..256 ||
            bounds.outMimeType !in setOf("image/png","image/jpeg"))return null
        val options=BitmapFactory.Options().apply{inScaled=false;inPreferredConfig=Bitmap.Config.ARGB_8888}
        return BitmapFactory.decodeByteArray(bytes,0,bytes.size,options)
    }
}
