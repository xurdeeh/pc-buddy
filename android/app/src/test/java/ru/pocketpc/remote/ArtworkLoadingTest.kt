package ru.pocketpc.remote

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Shader
import android.os.Looper
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.ByteArrayOutputStream
import java.net.URL
import java.security.MessageDigest
import java.security.cert.Certificate
import java.util.Base64
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import javax.net.ssl.HttpsURLConnection

/** Original, deterministic synthetic cover for UI fixtures; never packaged in the app. */
internal object CoverFixture {
    fun mountains():Bitmap {
        val b=Bitmap.createBitmap(128,128,Bitmap.Config.ARGB_8888)
        val c=Canvas(b);val p=Paint(Paint.ANTI_ALIAS_FLAG)
        p.shader=LinearGradient(0f,0f,0f,128f,intArrayOf(0xff080823.toInt(),0xff331668.toInt(),0xffbc47d3.toInt(),0xff261448.toInt()),floatArrayOf(0f,.43f,.74f,1f),Shader.TileMode.CLAMP)
        c.drawRect(0f,0f,128f,128f,p);p.shader=null
        val rand=java.util.Random(23)
        repeat(58){p.color=if(it%4==0)0xffebceff.toInt() else 0xff9579b0.toInt();c.drawCircle(rand.nextFloat()*128,rand.nextFloat()*59,.25f+rand.nextFloat()*.65f,p)}
        fun ridge(fill:Int,vararg points:Float){
            val path=Path().apply{moveTo(-1f,130f);for(i in points.indices step 2)lineTo(points[i],points[i+1]);lineTo(129f,130f);close()}
            p.color=fill;c.drawPath(path,p)
        }
        ridge(0xff40195b.toInt(),-1f,77f,16f,72f,35f,57f,46f,61f,70f,37f,82f,52f,102f,68f,129f,81f)
        ridge(0xff783098.toInt(),-1f,85f,21f,74f,35f,57f,31f,69f,45f,65f,70f,37f,62f,57f,74f,50f,82f,52f,103f,70f,129f,83f)
        ridge(0xff25133e.toInt(),-1f,89f,32f,81f,56f,87f,82f,71f,104f,80f,129f,88f)
        p.style=Paint.Style.STROKE;p.strokeWidth=1f;p.color=0xff9251b8.toInt()
        repeat(5){i->val y=92f+i*8;val path=Path().apply{moveTo(-2f,y);cubicTo(32f,y-9,48f,y+14,76f,y+3);cubicTo(98f,y-5,117f,y-7,130f,y-4)};c.drawPath(path,p)}
        return b
    }
    fun png(b:Bitmap)=ByteArrayOutputStream().use{out->check(b.compress(Bitmap.CompressFormat.PNG,100,out));out.toByteArray()}
    fun hash(b:ByteArray)=MessageDigest.getInstance("SHA-256").digest(b).joinToString(""){"%02x".format(it)}
    fun json(b:ByteArray)=JSONObject().put("ok",true).put("artwork_id",hash(b)).put("artwork_base64",Base64.getEncoder().encodeToString(b)).toString()
    fun api(fetch:()->String):RemoteApi{
        val p=JSONObject().put("url","https://192.168.10.2:47823").put("sha256","1".repeat(64)).put("token","2".repeat(64))
        val pair=Pairing.parse("pcr1:"+Base64.getUrlEncoder().withoutPadding().encodeToString(p.toString().toByteArray()))
        return RemoteApi(pair){url:URL->object:HttpsURLConnection(url){
            override fun getResponseCode():Int {assertEquals("/api/media/artwork",url.path);assertEquals("GET",requestMethod);assertFalse(instanceFollowRedirects);assertEquals("Bearer "+pair.token,getRequestProperty("Authorization"));return 200}
            override fun getInputStream()=fetch().byteInputStream()
            override fun connect(){};override fun disconnect(){};override fun usingProxy()=false
            override fun getCipherSuite()="TLS";override fun getLocalCertificates():Array<Certificate>?=null
            override fun getServerCertificates():Array<Certificate> = emptyArray()
        }}
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk=[34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ArtworkLoadingTest {
    private fun await(pred:()->Boolean){repeat(200){shadowOf(Looper.getMainLooper()).idle();if(pred())return;Thread.sleep(8)};assertTrue(pred())}
    private fun solid(color:Int)=Bitmap.createBitmap(3,3,Bitmap.Config.ARGB_8888).apply{eraseColor(color)}
    @Test fun coalescesTrackChangesAndNeverDisplaysAnOldCoverAcrossEpochs(){
        val ra=CoverFixture.png(solid(Color.RED));val rb=CoverFixture.png(solid(Color.BLUE))
        val aid=CoverFixture.hash(ra);val bid=CoverFixture.hash(rb)
        val entered=CountDownLatch(1);val release=CountDownLatch(1);val count=AtomicInteger()
        val a=CoverFixture.api {val first=count.incrementAndGet()==1; if(first){entered.countDown();check(release.await(3,TimeUnit.SECONDS))};CoverFixture.json(if(first)ra else rb)}
        val seen=mutableListOf<Int?>();val loader=ArtworkLoader{seen+=it?.getPixel(0,0)}
        try{
            loader.select(a,aid,0,1);assertTrue(entered.await(2,TimeUnit.SECONDS))
            loader.select(a,bid,0,1);loader.select(a,aid,0,1);loader.clear()
            loader.select(a,bid,1,1);loader.select(a,bid,1,1);release.countDown()
            await{Color.BLUE in seen};assertFalse(Color.RED in seen);assertEquals(2,count.get())
            repeat(10){loader.select(a,bid,1,1)};assertEquals(2,count.get())
            loader.clear();assertNull(seen.last())
            val reads=AtomicInteger();val newPC=CoverFixture.api{reads.incrementAndGet();CoverFixture.json(rb)}
            loader.select(newPC,bid,2,2);await{reads.get()==1 && seen.last()==Color.BLUE}
        }finally{release.countDown();loader.close()}
    }
    @Test fun aTemporaryCoverFailureCanRecoverOnALaterStatusWithoutPollingForever(){
        val bytes=CoverFixture.png(solid(Color.BLUE));val id=CoverFixture.hash(bytes);val calls=AtomicInteger()
        val api=CoverFixture.api{if(calls.incrementAndGet()==1)throw java.net.SocketTimeoutException("fixture");CoverFixture.json(bytes)}
        val seen=mutableListOf<Bitmap?>();val loader=ArtworkLoader{seen+=it}
        try{
            loader.select(api,id,0,0);await{calls.get()==1 && seen.size>=2}
            repeat(8){loader.select(api,id,0,0)};assertEquals(1,calls.get())
            org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofSeconds(16))
            assertEquals(1,calls.get())
            loader.select(api,id,0,0);await{seen.lastOrNull()!=null};assertEquals(2,calls.get())
            org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofSeconds(31))
            loader.select(api,id,0,0);assertEquals(2,calls.get())
        }finally{loader.close()}
    }
    @Test fun badArtworkIsNotRetriedOnEveryPollAndOversizeIsNeverDecoded(){
        val oversized=Bitmap.createBitmap(257,2,Bitmap.Config.ARGB_8888)
        val encoded=CoverFixture.png(oversized);assertNull(ArtworkData.bitmap(encoded));oversized.recycle()
        val id="3".repeat(64);val reads=AtomicInteger()
        val api=CoverFixture.api{reads.incrementAndGet();JSONObject().put("ok",true).put("artwork_id",id).put("artwork_base64","broken").toString()}
        val seen=mutableListOf<Bitmap?>();val loader=ArtworkLoader{seen+=it}
        try{
            loader.select(api,id,0,0);await{reads.get()==1 && seen.size>=2}
            repeat(12){loader.select(api,id,0,0)};assertEquals(1,reads.get());assertTrue(seen.all{it==null})
        }finally{loader.close()}
    }
}
