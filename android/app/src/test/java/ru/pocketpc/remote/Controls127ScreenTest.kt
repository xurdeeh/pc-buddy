package ru.pocketpc.remote

import android.app.AlertDialog
import android.app.Dialog
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.EditText
import android.widget.TextView
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import java.net.URL
import java.security.cert.Certificate
import java.util.Base64
import java.util.concurrent.CopyOnWriteArrayList
import javax.net.ssl.HttpsURLConnection

@RunWith(RobolectricTestRunner::class)
@Config(sdk=[34],qualifiers="w320dp-h640dp-xhdpi")
class Controls127ScreenTest {
    private fun field(a:MainActivity,key:String)=MainActivity::class.java.getDeclaredField(key).apply{isAccessible=true}
    private fun invoke(a:MainActivity,name:String,vararg args:Pair<Class<*>,Any>){
        MainActivity::class.java.getDeclaredMethod(name,*args.map{it.first}.toTypedArray()).also{it.isAccessible=true}.invoke(a,*args.map{it.second}.toTypedArray())
    }
    private fun nodes(v:View):List<View> = listOf(v)+if(v is ViewGroup)(0 until v.childCount).flatMap{nodes(v.getChildAt(it))}else emptyList()
    private fun find(root:View,label:String):View=nodes(root).first{it.isShown && (it.contentDescription==label || (it is TextView && it.text.toString()==label))}
    private fun await(pred:()->Boolean){repeat(200){shadowOf(Looper.getMainLooper()).idle();if(pred())return;Thread.sleep(8)};assertTrue(pred())}
    private fun status()=JSONObject("""{"ok":true,"pc_name":"Демо","capabilities":{"sleep":true,"restart":true,"power_timer":true,"media":true},"cpu_fan_rpm":0,"gpu_fan_rpm":950,"power_timer":null}""")
    private fun paired()=Pairing.parse("pcr1:"+Base64.getUrlEncoder().withoutPadding().encodeToString(JSONObject().put("url","https://192.168.10.2:47823").put("sha256","1".repeat(64)).put("token","2".repeat(64)).toString().toByteArray()))
    @Test @Config(sdk=[34],qualifiers="w393dp-h850dp-xhdpi")
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    fun nativePreviewAtPhoneSize(){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get()
        try {
            invoke(a,"dashboard")
            val j=status().put("cpu_percent",17).put("cpu_temp_c",46).put("cpu_fan_rpm",1200)
                .put("gpu_percent",32).put("gpu_temp_c",48).put("ram_used_bytes",11489037516L).put("ram_total_bytes",34359738368L)
                .put("vram_used_bytes",4294967296L).put("vram_total_bytes",12884901888L).put("volume_percent",42).put("muted",false)
                .put("pc_name","Домашний ПК").put("power_timer",JSONObject("""{"action":"shutdown","remaining_seconds":1782}"""))
            val root=a.findViewById<View>(android.R.id.content)
            fun sized(v:View,heightMode:Int=View.MeasureSpec.EXACTLY){
                v.measure(View.MeasureSpec.makeMeasureSpec(786,View.MeasureSpec.EXACTLY),View.MeasureSpec.makeMeasureSpec(1700,heightMode))
                v.layout(0,0,v.measuredWidth,v.measuredHeight)
            }
            fun export(file:String,dialog:Dialog?=null){
                sized(root)
                val bmp=android.graphics.Bitmap.createBitmap(786,1700,android.graphics.Bitmap.Config.ARGB_8888)
                try{
                    val canvas=android.graphics.Canvas(bmp);root.draw(canvas)
                    if(dialog!=null){
                        canvas.drawColor(0xa6000000.toInt())
                        val content=dialog.findViewById<View>(android.R.id.content);sized(content,View.MeasureSpec.AT_MOST)
                        canvas.translate(0f,(1700-content.measuredHeight).toFloat());content.draw(canvas)
                    }
                    val dir=java.io.File("build/qa-screens").apply{mkdirs()}
                    java.io.File(dir,file).outputStream().use{assertTrue(bmp.compress(android.graphics.Bitmap.CompressFormat.PNG,90,it))}
                }finally{bmp.recycle()}
            }
            invoke(a,"update",JSONObject::class.java to j);export("127-dashboard.png")
            assertTrue(find(root,"Следующий трек").measuredHeight>=96)
            val art=CoverFixture.mountains();val bytes=CoverFixture.png(art);art.recycle()
            val fake=CoverFixture.api{CoverFixture.json(bytes)}
            field(a,"api").set(a,fake)
            val track=JSONObject().put("title","Night Drive").put("artist","Neon Waves").put("state","playing").put("artwork_id",CoverFixture.hash(bytes))
            j.put("now_playing",track);invoke(a,"update",JSONObject::class.java to j)
            val card=nodes(root).filterIsInstance<NowPlayingCard>().single()
            await{nodes(card).filterIsInstance<android.widget.ImageView>().any{(it.drawable as? android.graphics.drawable.BitmapDrawable)?.bitmap?.width==128}}
            export("128-music-playing.png")
            j.put("network",JSONObject("""{"kind":"ethernet","download_bps":125000000,"upload_bps":8400000}"""))
            invoke(a,"update",JSONObject::class.java to j);export("130-network-music.png")
            j.remove("network");invoke(a,"update",JSONObject::class.java to j)
            assertTrue(find(root,"Приостановить").measuredHeight>=96)
            track.put("state","paused");invoke(a,"update",JSONObject::class.java to j);export("128-music-paused.png")
            assertTrue(find(root,"Воспроизвести").isEnabled)
            j.getJSONObject("capabilities").put("display_off",true).put("quick_launch",true)
            val demoApps=org.json.JSONArray()
            for((i,entry) in listOf("Chrome" to "browser","Steam" to "game","Spotify" to "music").withIndex()){
                demoApps.put(JSONObject().put("id",(i+1).toString().padStart(32,'0')).put("name",entry.first).put("icon",entry.second))
            }
            j.put("apps",demoApps);j.put("power_timer",JSONObject.NULL);track.put("state","playing")
            invoke(a,"update",JSONObject::class.java to j);export("129-dashboard-top.png")
            val scroll=nodes(root).filterIsInstance<android.widget.ScrollView>().first()
            scroll.scrollTo(0,scroll.getChildAt(0).height)
            export("129-dashboard-commands.png");assertTrue(find(root,"Steam").measuredHeight>=96)
            scroll.scrollTo(0,0)
            j.remove("now_playing");field(a,"api").set(a,null)
            j.put("power_timer",JSONObject.NULL);invoke(a,"update",JSONObject::class.java to j)
            find(root,"Таймер").performClick();val dlg=ShadowDialog.getLatestDialog();assertTrue(dlg.isShowing)
            export("127-timer.png",dlg);dlg.dismiss()
        } finally {ctl.pause().stop().destroy()}
    }
    @Test fun v129ShowsOnlyFreshSupportedCommandsAndForgetsRemovedTiles(){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get()
        try {
            invoke(a,"dashboard");val root=a.findViewById<View>(android.R.id.content)
            val j=status()
            fun refresh(){invoke(a,"update",JSONObject::class.java to j)}
            fun visible(s:String)=nodes(root).any{it.isShown && it is TextView && it.text.toString()==s}
            fun checkHidden(){assertFalse(visible("Погасить экраны"));assertFalse(visible("Быстрые команды"))}
            refresh();checkHidden()
            val caps=j.getJSONObject("capabilities").put("display_off",true).put("quick_launch",true)
            fun item(n:Int)=JSONObject().put("id",n.toString(16).padStart(32,'0')).put("name","Программа $n").put("icon","app")
            val apps=org.json.JSONArray();for(i in 1..5)apps.put(item(i));j.put("apps",apps);refresh()
            assertTrue(find(root,"Погасить экраны").isEnabled);assertNotNull(find(root,"Быстрые команды"))
            val first=find(root,"Программа 1");val third=find(root,"Программа 3")
            assertSame("three tiles per row",first.parent,third.parent)
            assertNotSame(first.parent,find(root,"Программа 4").parent)
            assertSame(find(root,"Таймер").parent,find(root,"Погасить экраны").parent)
            val previousFirst=first;refresh();assertSame("polling does not reconstruct tiles",previousFirst,find(root,"Программа 1"))
            j.put("apps",org.json.JSONArray().put(item(5)));refresh()
            assertFalse(visible("Программа 1"));assertTrue(visible("Программа 5"))
            j.put("apps",org.json.JSONArray());refresh();assertFalse(visible("Быстрые команды"))
            caps.put("display_off","true");refresh();checkHidden()
            caps.put("display_off",true);j.put("apps",apps);refresh()
            invoke(a,"offline",String::class.java to "Нет связи",Boolean::class.javaPrimitiveType!! to true);checkHidden()
        } finally {ctl.pause().stop().destroy()}
    }
    @Test fun v129ActualTapsOnlySendCurrentPinnedIdsOnce(){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get();val p=paired()
        val calls=CopyOnWriteArrayList<Pair<String,String>>();val id="c".repeat(32)
        val metadataMethods=CopyOnWriteArrayList<String>()
        fun commandCalls():List<Pair<String,String>> {
            // update() independently schedules the existing read-only update metadata GET.
            // That request may complete before or after a button tap, but must have no body.
            assertTrue(calls.filter{it.first=="/api/update/android"}.all{it.second.isEmpty()})
            assertTrue(metadataMethods.all{it=="GET"})
            return calls.filter{it.first!="/api/status" && it.first!="/api/update/android"}
        }
        val j=status();j.getJSONObject("capabilities").put("display_off",true).put("quick_launch",true)
        j.put("apps",org.json.JSONArray().put(JSONObject().put("id",id).put("name","Почта").put("icon","app")))
        val api=RemoteApi(p){u:URL->object:HttpsURLConnection(u){
            val bytes=java.io.ByteArrayOutputStream()
            override fun getResponseCode():Int {
                if(u.path=="/api/update/android")metadataMethods+=requestMethod
                calls+=u.path to bytes.toString("UTF-8")
                return if(u.path=="/api/update/android")404 else 200
            }
            override fun getInputStream()=(if(u.path=="/api/status")j.toString()else """{"ok":true}""").byteInputStream()
            override fun getOutputStream()=bytes;override fun connect(){};override fun disconnect(){};override fun usingProxy()=false
            override fun getCipherSuite()="TLS";override fun getLocalCertificates():Array<Certificate>?=null;override fun getServerCertificates():Array<Certificate> = emptyArray()
        }}
        try{
            field(a,"currentPair").set(a,p);field(a,"api").set(a,api);invoke(a,"dashboard");invoke(a,"update",JSONObject::class.java to j)
            val root=a.findViewById<View>(android.R.id.content)
            val phone=find(root,"Погасить экраны");val tile=find(root,"Почта")
            phone.performClick();phone.performClick()
            await{calls.any{it.first=="/api/status"} && !field(a,"busy").getBoolean(a)}
            assertEquals(listOf("/api/display/off" to "{}"),commandCalls())
            tile.performClick();tile.performClick()
            await{calls.count{it.first=="/api/status"}>=2 && !field(a,"busy").getBoolean(a)}
            assertEquals("""{"id":"$id"}""",calls.single{it.first=="/api/launch"}.second)
            // While a status read is pending, the visible last sample alone cannot authorize an old tap.
            field(a,"sampledAt").setLong(a,android.os.SystemClock.elapsedRealtime()-QuickApps.MAX_AGE_MS)
            tile.performClick();phone.performClick();assertFalse(field(a,"busy").getBoolean(a))
            invoke(a,"enable");assertFalse(tile.isShown);assertFalse(phone.isShown)
            invoke(a,"update",JSONObject::class.java to j);j.put("apps",org.json.JSONArray());invoke(a,"update",JSONObject::class.java to j)
            tile.performClick();assertFalse(field(a,"busy").getBoolean(a))
            assertEquals(listOf("/api/display/off" to "{}", "/api/launch" to """{"id":"$id"}"""),commandCalls())
        }finally{ctl.pause().stop().destroy()}
    }
    @Test fun featureVisibilityTracksPairedServerAndIgnoresLegacyFanMetrics(){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get()
        try{
            invoke(a,"dashboard");val root=a.findViewById<View>(android.R.id.content)
            invoke(a,"update",JSONObject::class.java to JSONObject().put("ok",true))
            assertTrue(find(root,"Выключить").isEnabled);assertFalse(nodes(root).any{it.isShown && it.contentDescription=="Следующий трек"})
            val j=status();invoke(a,"update",JSONObject::class.java to j)
            for(label in listOf("Предыдущий трек","Воспроизведение или пауза","Следующий трек","Сон","Перезагрузить","Таймер"))assertTrue(label,find(root,label).isEnabled)
            assertTrue(nodes(root).none{it is TextView && it.isShown && ("об/мин" in it.text || "Обороты" in it.text)})
            j.remove("cpu_fan_rpm");j.put("gpu_sample_age_ms",10000);j.put("power_timer",JSONObject("""{"action":"sleep","remaining_seconds":1782}"""))
            invoke(a,"update",JSONObject::class.java to j)
            assertTrue(nodes(root).none{it is TextView && it.isShown && "об/мин" in it.text})
            assertNotNull(find(root,"29:42"));assertTrue(find(root,"Отменить").isEnabled)
            invoke(a,"offline",String::class.java to "Нет связи",Boolean::class.javaPrimitiveType!! to true)
            assertTrue(nodes(root).none{it.isShown && (it.contentDescription=="Следующий трек" || it is TextView && it.text=="29:42")})
        } finally {ctl.pause().stop().destroy()}
    }
    @Test fun editingTimerUsesOneConfirmationAndNoActionOnPause(){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get();val p=paired()
        val calls=CopyOnWriteArrayList<Pair<String,String>>();val j=status()
        val api=RemoteApi(p){u:URL->object:HttpsURLConnection(u){
            val bytes=java.io.ByteArrayOutputStream()
            override fun getResponseCode():Int {calls+=u.path to bytes.toString("UTF-8");return 200}
            override fun getInputStream()=(if(u.path=="/api/status")j.toString()else JSONObject().put("ok",true).put("challenge","c".repeat(48)).toString()).byteInputStream()
            override fun getOutputStream()=bytes;override fun connect(){};override fun disconnect(){};override fun usingProxy()=false
            override fun getCipherSuite()="TLS";override fun getLocalCertificates():Array<Certificate>?=null;override fun getServerCertificates():Array<Certificate> = emptyArray()
        }}
        try{
            field(a,"currentPair").set(a,p);field(a,"api").set(a,api);invoke(a,"dashboard");invoke(a,"update",JSONObject::class.java to j)
            val root=a.findViewById<View>(android.R.id.content)
            find(root,"Таймер").performClick();val dlg=ShadowDialog.getLatestDialog()
            assertTrue(dlg.isShowing);val sheet=dlg.window!!.decorView
            find(sheet,"Свой").performClick();val custom=nodes(sheet).filterIsInstance<EditText>().single{it.isShown}
            custom.setText("0");assertFalse(find(sheet,"Запустить").isEnabled)
            custom.setText("1441");assertFalse(find(sheet,"Запустить").isEnabled)
            custom.setText("7");find(sheet,"Сон").performClick();assertTrue(find(sheet,"Запустить").performClick())
            await{(field(a,"confirmDialog").get(a) as? AlertDialog)?.isShowing==true}
            val prep=calls.single{it.first=="/api/action/prepare"}.second.let(::JSONObject)
            assertEquals("sleep",prep.getString("action"));assertEquals(420,prep.getInt("delay_seconds"));assertTrue(calls.none{it.first=="/api/action/confirm"})
            ctl.pause();assertNull(field(a,"confirmDialog").get(a));assertTrue(calls.none{it.first=="/api/action/confirm"})
        }finally{if(!a.isDestroyed)ctl.stop().destroy()}
    }
}
