package ru.pocketpc.remote

import android.graphics.Bitmap
import android.graphics.Canvas
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.TextView
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import java.util.Base64

@RunWith(RobolectricTestRunner::class)
@Config(sdk=[34],qualifiers="en-rUS-w393dp-h852dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ScreenTest {
    @org.junit.Before fun excludeLivePublicFeedFromUiFixtures() {
        // UI tests are deterministic; a separate transport test exercises the signed channel.
        org.robolectric.RuntimeEnvironment.getApplication().getSharedPreferences("global_releases_v1",0)
            .edit().putLong("last",System.currentTimeMillis()).commit()
    }
    private fun get(a:MainActivity,key:String):Any=MainActivity::class.java.getDeclaredField(key).let{it.isAccessible=true;requireNotNull(it.get(a)) { "Uninitialized test field: $key" }}
    private fun invoke(a:MainActivity,s:String,vararg param:Pair<Class<*>,Any>){
        MainActivity::class.java.getDeclaredMethod(s,*param.map{it.first}.toTypedArray()).also{it.isAccessible=true}.invoke(a,*param.map{it.second}.toTypedArray())
    }
    private fun capture(a:MainActivity,file:String,v:View=a.findViewById(android.R.id.content),w:Int=786,h:Int=1628){
        v.measure(View.MeasureSpec.makeMeasureSpec(w,View.MeasureSpec.EXACTLY),View.MeasureSpec.makeMeasureSpec(h,View.MeasureSpec.EXACTLY));v.layout(0,0,w,h)
        val b=Bitmap.createBitmap(w,h,Bitmap.Config.ARGB_8888);v.draw(Canvas(b))
        val dir=File("build/qa-screens");dir.mkdirs();File(dir,file+".png").outputStream().use{b.compress(Bitmap.CompressFormat.PNG,90,it)}
    }
    @Test @Config(sdk=[34],qualifiers="en-rUS-w320dp-h568dp-xhdpi")
    fun wakeActionAboveHelpAndStatusOnSmallLargeTextScreen(){
        org.robolectric.RuntimeEnvironment.setFontScale(2f)
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get()
        try {
            val j=JSONObject().put("url","https://192.168.213.2:47823").put("sha256","1".repeat(64)).put("token","2".repeat(64))
            val fixture=Pairing.parse("pcr1:"+Base64.getUrlEncoder().withoutPadding().encodeToString(j.toString().toByteArray()))
            val saved=MainActivity::class.java.getDeclaredField("currentPair").apply{isAccessible=true}
            var sends=0;a.wakeTransport={_,_->sends++}
            saved.set(a,fixture);invoke(a,"dashboard")
            val root=a.findViewById<View>(android.R.id.content)
            val page=get(a,"page") as android.widget.LinearLayout
            val scroll=get(a,"screenScroll") as android.widget.ScrollView
            val capsule=(get(a,"face") as View).parent as View
            val button=get(a,"wakeButton") as android.widget.ImageButton
            val wakeCard=get(a,"wakeCard") as View
            val hint=get(a,"wakeHint") as View
            val status=get(a,"status") as View
            val retry=get(a,"retryTop") as View
            fun layout(){
                root.measure(View.MeasureSpec.makeMeasureSpec(640,View.MeasureSpec.EXACTLY),View.MeasureSpec.makeMeasureSpec(1136,View.MeasureSpec.EXACTLY))
                root.layout(0,0,640,1136);scroll.scrollTo(0,0)
            }
            fun rect(v:View)=android.graphics.Rect().apply{v.getDrawingRect(this);scroll.offsetDescendantRectToMyCoords(v,this)}
            fun inFirstViewport(expected:String){
                layout()
                assertEquals(expected,button.contentDescription.toString());assertNotNull(button.drawable)
                assertSame("Power and retry share connection row",button.parent,retry.parent)
                assertEquals("Row follows connection status",page.indexOfChild(status)+1,page.indexOfChild(wakeCard))
                assertEquals("Status follows mascot",page.indexOfChild(capsule)+1,page.indexOfChild(status))
                assertEquals("Power on the left",0,(wakeCard as android.widget.LinearLayout).indexOfChild(button))
                assertTrue("Mascot stays compact at 320dp / 2x font",rect(capsule).height()<=280)
                assertTrue("Wake button is reachable without scrolling",button.isShown && button.isEnabled && rect(button).bottom<=scroll.height)
                assertTrue("Help does not push action down",rect(button).bottom<=rect(hint).top)
                if(status.isShown)assertTrue(rect(status).bottom<=rect(button).top)
                if(retry.isShown)assertTrue(rect(button).right<rect(retry).left)
                assertEquals(96,button.measuredWidth);assertTrue(button.measuredHeight>=96)
            }
            fun descriptionCount(s:String):Int{
                fun nodes(v:View):List<View> = listOf(v)+if(v is android.view.ViewGroup)(0 until v.childCount).flatMap{nodes(v.getChildAt(it))}else emptyList()
                return nodes(root).count{it.isShown && it.contentDescription==s}
            }
            assertEquals(2f,a.resources.configuration.fontScale,0.01f)
            assertEquals("Подключение",(get(a,"badge") as TextView).text.toString())
            // No MAC on first render still offers setup in the primary action, not hidden under help.
            inFirstViewport("Указать MAC-адрес");assertEquals(1,descriptionCount("Указать MAC-адрес"))
            assertTrue(button.performClick());val dialog=org.robolectric.shadows.ShadowDialog.getLatestDialog() as android.app.AlertDialog
            assertTrue(dialog.isShowing);assertEquals(0,sends)
            dialog.getButton(android.app.AlertDialog.BUTTON_NEGATIVE).performClick()
            saved.set(a,fixture.withWake("02:12:34:56:78:9a","192.168.213.255"))
            invoke(a,"offline",String::class.java to "Подключаемся к компьютеру…",Boolean::class.javaPrimitiveType!! to false)
            inFirstViewport("Включить ПК")
            invoke(a,"offline",String::class.java to "Компьютер недоступен. Проверь Wi-Fi и программу на ПК.",Boolean::class.javaPrimitiveType!! to true)
            inFirstViewport("Включить ПК");assertEquals(1,descriptionCount("Включить ПК"))
            capture(a,"130-wake-small-large-text",root,640,1136)
            assertEquals(0,sends)
            invoke(a,"update",JSONObject::class.java to JSONObject().put("pc_name","Домашний ПК"))
            layout()
            assertFalse(button.isShown);assertEquals(View.GONE,wakeCard.visibility);assertFalse(hint.isShown)
            assertFalse(status.isShown);assertFalse(retry.isShown)
            val cpu=(get(a,"fields") as Map<*,*>)["cpu"] as View
            val firstMetrics=(cpu.parent as View).parent as View
            assertEquals("No placeholder between mascot and metrics",36,rect(firstMetrics).top-rect(capsule).bottom)
            assertEquals(0,sends)
        }finally{ctl.pause().stop().destroy()}
    }
    @Test fun networkCardOnlyShownWithCompleteTypedFreshRates(){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get()
        try{
            invoke(a,"dashboard")
            val network=get(a,"networkCard") as View
            val root=a.findViewById<View>(android.R.id.content)
            fun nodes(v:View):List<View> = listOf(v)+if(v is android.view.ViewGroup)(0 until v.childCount).flatMap{nodes(v.getChildAt(it))}else emptyList()
            fun texts()=nodes(root).filterIsInstance<TextView>().filter{it.isShown}.map{it.text.toString()}
            val j=JSONObject("""{"ok":true,"pc_name":"Домашний ПК","cpu_percent":17,"cpu_temp_c":46,"ram_used_bytes":11489037516,"ram_total_bytes":34359738368,"gpu_percent":32,"gpu_temp_c":48,"vram_used_bytes":4294967296,"vram_total_bytes":12884901888,"volume_percent":42,"network":{"kind":"ethernet","download_bps":125000000,"upload_bps":8400000}}""")
            fun update(){invoke(a,"update",JSONObject::class.java to j)}
            update();assertTrue(network.isShown);assertTrue("Скорость сети" in texts());assertTrue("Ethernet" in texts());assertTrue(texts().any{"125 Мбит/с" in it});assertTrue(texts().any{"8,4 Мбит/с" in it})
            capture(a,"130-network-ethernet")
            j.put("network",JSONObject("""{"kind":"wifi","download_bps":0,"upload_bps":0}"""));update()
            assertTrue(network.isShown);assertTrue("Wi-Fi" in texts());assertTrue(texts().count{"0 бит/с" in it}==2)
            for(bad in listOf(JSONObject.NULL,JSONObject("""{"kind":"wifi","download_bps":7.5,"upload_bps":10}"""),JSONObject("""{"kind":"wifi","download_bps":10}"""),JSONObject("""{"kind":"other","download_bps":0,"upload_bps":0}"""))){
                j.put("network",bad);update();assertFalse(network.isShown);assertFalse("Скорость сети" in texts())
            }
            j.remove("network");update();assertFalse(network.isShown)
            j.put("network",JSONObject("""{"kind":"ethernet","download_bps":125000000,"upload_bps":8400000}"""));update()
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(QuickApps.MAX_AGE_MS,java.util.concurrent.TimeUnit.MILLISECONDS)
            assertFalse("Stale rates must disappear without waiting for another response",network.isShown)
            assertFalse(texts().any{"125 Мбит/с" in it});update()
            invoke(a,"offline",String::class.java to "Нет связи",Boolean::class.javaPrimitiveType!! to true)
            assertFalse(network.isShown);assertFalse(texts().any{"125 Мбит/с" in it})
        }finally{ctl.pause().stop().destroy()}
    }
    @Test fun explicitWakeTapUpdatesStateAndDoesNotRepeatOrSendRealPackets(){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get()
        val j=JSONObject().put("url","https://192.168.213.2:47823").put("sha256","1".repeat(64)).put("token","2".repeat(64))
        val pair=Pairing.parse("pcr1:"+Base64.getUrlEncoder().withoutPadding().encodeToString(j.toString().toByteArray())).withWake("02:12:34:56:78:9a","192.168.213.255")
        MainActivity::class.java.getDeclaredField("currentPair").apply{isAccessible=true;set(a,pair)}
        val count=java.util.concurrent.atomic.AtomicInteger();val sent=java.util.concurrent.CountDownLatch(1)
        a.wakeTransport={_,p->assertEquals(pair.wakeMac,p.wakeMac);count.incrementAndGet();sent.countDown()}
        invoke(a,"dashboard");invoke(a,"offline",String::class.java to "Нет связи",Boolean::class.javaPrimitiveType!! to true)
        val button=get(a,"wakeButton") as android.widget.ImageButton
        assertEquals(0,count.get());assertTrue(button.performClick());assertTrue(sent.await(2,java.util.concurrent.TimeUnit.SECONDS))
        // Let the worker post its completion, without advancing elapsed time through the cooldown.
        repeat(30){org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();if((get(a,"badge") as TextView).text!="Ожидаем ПК")Thread.sleep(8)}
        assertEquals("Ожидаем ПК",(get(a,"badge") as TextView).text.toString());assertFalse(button.isEnabled);assertEquals("Отправить ещё раз",button.contentDescription);assertEquals(1,count.get())
        invoke(a,"poll");assertEquals(1,count.get())
        invoke(a,"update",JSONObject::class.java to JSONObject().put("pc_name","Домашний ПК"));assertEquals("В сети",(get(a,"badge") as TextView).text.toString())
        ctl.pause().stop().destroy()
    }
    @Test fun nativePairingValidationAndDashboardStates(){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get()
        capture(a,"01-pairing");(get(a,"secret") as EditText).setText("bad")
        (get(a,"connButton") as Button).performClick();assertTrue((get(a,"errorText") as TextView).text.isNotBlank());capture(a,"02-validation")
        val j=JSONObject().put("url","https://192.168.213.2:47823").put("sha256","1".repeat(64)).put("token","2".repeat(64))
        val fixturePair=Pairing.parse("pcr1:"+Base64.getUrlEncoder().withoutPadding().encodeToString(j.toString().toByteArray()))
        val activePair=MainActivity::class.java.getDeclaredField("currentPair").apply{isAccessible=true}
        activePair.set(a,fixturePair);invoke(a,"dashboard");assertFalse((get(a,"shutdown") as Button).isEnabled)
        assertTrue((get(a,"wakeButton") as android.widget.ImageButton).isEnabled)
        assertEquals("Указать MAC-адрес",(get(a,"wakeButton") as android.widget.ImageButton).contentDescription.toString())
        activePair.set(a,fixturePair.withWake("02:12:34:56:78:9a","192.168.213.255"));
        invoke(a,"offline",String::class.java to "Компьютер недоступен. Проверь Wi-Fi и программу на ПК.",Boolean::class.javaPrimitiveType!! to true);capture(a,"03-offline")
        capture(a,"130-wake-offline")
        assertTrue((get(a,"wakeButton") as android.widget.ImageButton).isEnabled)
        assertEquals("Включить ПК",(get(a,"wakeButton") as android.widget.ImageButton).contentDescription.toString())
        assertEquals(View.VISIBLE,(get(a,"wakeCard") as View).visibility)
        val fixture=JSONObject("""{"ok":true,"pc_name":"Домашний ПК","cpu_percent":17,"cpu_temp_c":null,"ram_used_bytes":11489037516,"ram_total_bytes":34359738368,"gpu_name":"Sample GPU","gpu_percent":32,"gpu_temp_c":48,"vram_used_bytes":4294967296,"vram_total_bytes":12884901888,"volume_percent":42,"muted":false,"apps":[{"id":"calculator","name":"Калькулятор"},{"id":"notepad","name":"Блокнот"}]}""")
        invoke(a,"update",JSONObject::class.java to fixture)
        assertTrue((get(a,"shutdown") as Button).isEnabled);assertEquals(View.GONE,(get(a,"wakeCard") as View).visibility);assertEquals("42%",(get(a,"volLabel") as TextView).text.toString());capture(a,"06-dashboard-missing-sensor");fixture.put("cpu_temp_c",46);invoke(a,"update",JSONObject::class.java to fixture);capture(a,"04-dashboard-sample")
        invoke(a,"showConfirm",String::class.java to "shutdown",String::class.java to "a".repeat(48))
        val dlg=get(a,"confirmDialog") as android.app.AlertDialog
        assertTrue(dlg.isShowing);assertEquals("Выключить",dlg.getButton(android.app.AlertDialog.BUTTON_POSITIVE).text.toString())
        capture(a,"05-confirmation",dlg.window!!.decorView)
        dlg.getButton(android.app.AlertDialog.BUTTON_NEGATIVE).performClick()
        ctl.pause().stop().destroy()
    }
}
