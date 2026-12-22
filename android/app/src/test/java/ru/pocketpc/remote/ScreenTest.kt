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
    private fun capture(a:MainActivity,file:String,v:View=a.findViewById(android.R.id.content)){

        val w=786;val h=1628
        v.measure(View.MeasureSpec.makeMeasureSpec(w,View.MeasureSpec.EXACTLY),View.MeasureSpec.makeMeasureSpec(h,View.MeasureSpec.EXACTLY));v.layout(0,0,w,h)
        val b=Bitmap.createBitmap(w,h,Bitmap.Config.ARGB_8888);v.draw(Canvas(b))
        val dir=File("build/qa-screens");dir.mkdirs();File(dir,file+".png").outputStream().use{b.compress(Bitmap.CompressFormat.PNG,90,it)}
    }
    @Test fun explicitWakeTapUpdatesStateAndDoesNotRepeatOrSendRealPackets(){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get()
        val j=JSONObject().put("url","https://192.168.213.2:47823").put("sha256","1".repeat(64)).put("token","2".repeat(64))
        val pair=Pairing.parse("pcr1:"+Base64.getUrlEncoder().withoutPadding().encodeToString(j.toString().toByteArray())).withWake("02:12:34:56:78:9a","192.168.213.255")
        MainActivity::class.java.getDeclaredField("currentPair").apply{isAccessible=true;set(a,pair)}
        val count=java.util.concurrent.atomic.AtomicInteger();val sent=java.util.concurrent.CountDownLatch(1)
        a.wakeTransport={_,p->assertEquals(pair.wakeMac,p.wakeMac);count.incrementAndGet();sent.countDown()}
        invoke(a,"dashboard");invoke(a,"offline",String::class.java to "Нет связи",Boolean::class.javaPrimitiveType!! to true)
        val button=get(a,"wakeButton") as Button
        assertEquals(0,count.get());assertTrue(button.performClick());assertTrue(sent.await(2,java.util.concurrent.TimeUnit.SECONDS))
        // Let the worker post its completion, without advancing elapsed time through the cooldown.
        repeat(30){org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();if((get(a,"badge") as TextView).text!="Ожидаем ПК")Thread.sleep(8)}
        assertEquals("Ожидаем ПК",(get(a,"badge") as TextView).text.toString());assertFalse(button.isEnabled);assertEquals(1,count.get())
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
        assertTrue((get(a,"wakeButton") as Button).isEnabled)
        assertEquals("Указать MAC-адрес",(get(a,"wakeButton") as Button).text.toString())
        activePair.set(a,fixturePair.withWake("02:12:34:56:78:9a","192.168.213.255"));
        invoke(a,"offline",String::class.java to "Компьютер недоступен. Проверь Wi-Fi и программу на ПК.",Boolean::class.javaPrimitiveType!! to true);capture(a,"03-offline")
        assertTrue((get(a,"wakeButton") as Button).isEnabled)
        assertEquals("Включить ПК",(get(a,"wakeButton") as Button).text.toString())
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
