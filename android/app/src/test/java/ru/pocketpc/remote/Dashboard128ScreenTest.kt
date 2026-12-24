package ru.pocketpc.remote

import android.app.AlertDialog
import android.net.ConnectivityManager
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.EditText
import android.widget.TextView
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import org.robolectric.shadows.ShadowToast
import java.util.Base64
import java.util.concurrent.CopyOnWriteArrayList

@RunWith(RobolectricTestRunner::class)
@Config(sdk=[34],qualifiers="w393dp-h850dp-xhdpi")
class Dashboard128ScreenTest {
    private val mac="02:12:34:56:78:9A"
    private val manual="02:12:34:56:78:9B"
    private fun pair()=Pairing.parse("pcr1:"+Base64.getUrlEncoder().withoutPadding().encodeToString(
        JSONObject().put("url","https://192.168.10.2:47823").put("sha256","1".repeat(64)).put("token","2".repeat(64)).toString().toByteArray()))
    private fun field(key:String)=MainActivity::class.java.getDeclaredField(key).apply{isAccessible=true}
    private fun call(a:MainActivity,key:String,vararg args:Pair<Class<*>,Any>){
        MainActivity::class.java.getDeclaredMethod(key,*args.map{it.first}.toTypedArray()).apply{isAccessible=true}.invoke(a,*args.map{it.second}.toTypedArray())
    }
    private fun status(a:MainActivity,j:JSONObject=JSONObject())=call(a,"update",JSONObject::class.java to j)
    private fun offline(a:MainActivity)=call(a,"offline",String::class.java to "Нет связи",Boolean::class.javaPrimitiveType!! to true)
    private fun nodes(v:View):List<View> = listOf(v)+if(v is ViewGroup)(0 until v.childCount).flatMap{nodes(v.getChildAt(it))}else emptyList()
    private fun await(pred:()->Boolean){repeat(200){shadowOf(Looper.getMainLooper()).idle();if(pred())return;Thread.sleep(8)};assertTrue(pred())}
    private fun dashboard(p:Pairing, fn:(MainActivity)->Unit){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get()
        try{
            field("currentPair").set(a,p);call(a,"dashboard")
            val root=a.findViewById<View>(android.R.id.content)
            nodes(root).filterIsInstance<Button>().single{it.text.startsWith("Дополнительно")}.performClick()
            fn(a)
        }finally{ctl.pause().stop().destroy()}
    }
    @Before fun suppressLiveAutomaticChecks(){
        RuntimeEnvironment.getApplication().getSharedPreferences("global_releases_v1",0).edit().putLong("last",System.currentTimeMillis()).commit()
    }
    @Suppress("DEPRECATION")
    @Test fun oneManualUpdateChecksPublicOrFallsBackToPairedPc(){
        dashboard(pair()){a->
            val extra=field("extra").get(a) as ViewGroup
            val checks=nodes(extra).filterIsInstance<Button>().filter{it.isShown && it.text.startsWith("Проверить обновлен")}
            assertEquals(listOf("Проверить обновления приложения"),checks.map{it.text.toString()})
            if(GlobalRelease.configured(a)){
                // Exercise the real public branch on a synthetic metered network. Never approve a download.
                val mobile=org.robolectric.shadows.ShadowNetworkInfo.newInstance(android.net.NetworkInfo.DetailedState.CONNECTED,ConnectivityManager.TYPE_MOBILE,0,true,true)
                shadowOf(a.getSystemService(ConnectivityManager::class.java)).setActiveNetworkInfo(mobile)
                assertTrue(GlobalRelease.metered(a));await{field("globalRunning").get(a)==false}
                checks.single().performClick();val dlg=ShadowDialog.getLatestDialog() as AlertDialog
                assertTrue(dlg.isShowing);assertEquals("Проверить и скачать",dlg.getButton(AlertDialog.BUTTON_POSITIVE).text);dlg.dismiss()
            }else{
                checks.single().performClick();assertEquals("Для проверки нужен подключённый ПК",ShadowToast.getTextOfLatestToast())
            }
        }
    }
    @Test fun expandedMenuOffersOneFullWidthForgetActionWithoutManualRefresh(){
        val paired=pair()
        dashboard(paired){a->
            val extra=field("extra").get(a) as ViewGroup
            val root=a.findViewById<View>(android.R.id.content)
            root.measure(View.MeasureSpec.makeMeasureSpec(786,View.MeasureSpec.EXACTLY),View.MeasureSpec.makeMeasureSpec(1700,View.MeasureSpec.EXACTLY))
            root.layout(0,0,root.measuredWidth,root.measuredHeight)
            val buttons=nodes(extra).filterIsInstance<Button>().filter{it.isShown}
            assertFalse("The connected dashboard is already refreshed automatically",buttons.any{it.text=="Обновить данные"})
            val forget=buttons.single{it.text=="Забыть ПК"}
            val check=buttons.single{it.text=="Проверить обновления приложения"}
            assertTrue(check.width>0);assertEquals(check.width,forget.width)
            assertTrue(forget.performClick())
            val dialog=ShadowDialog.getLatestDialog() as AlertDialog;assertTrue(dialog.isShowing)
            dialog.getButton(AlertDialog.BUTTON_NEGATIVE).performClick()
            await{!dialog.isShowing};assertEquals(paired,field("currentPair").get(a))
        }
    }
    @Test fun autoWakeDoesNotClutterConnectedMenuOrLeaveDoubleSpacing(){
        val p=pair();dashboard(p.withWake(mac,"192.168.10.255")){a->
            status(a);val extra=field("extra").get(a) as ViewGroup;val wake=field("wakeSettings").get(a) as Button
            assertFalse(wake.isShown)
            val children=(0 until extra.childCount).map(extra::getChildAt).filter{it.visibility!=View.GONE}
            val between=children.dropWhile{it!==field("mute").get(a)}.drop(1).takeWhile{it !is Button}
            assertEquals(1,between.size)
            offline(a);assertTrue(wake.isShown && wake.isEnabled)
            field("currentPair").set(a,p.withWake(manual,null,true));status(a);assertTrue(wake.isShown && wake.isEnabled)
            field("currentPair").set(a,p);status(a);assertTrue(wake.isShown && wake.isEnabled)
        }
    }
    @Test fun offlineLearnedMacCanBeCorrectedAndSavedWithoutWakingPc(){
        val p=pair().withWake(mac,"192.168.10.255")
        dashboard(p){a->
            var sent=0;a.wakeTransport={_,_->sent++}
            val wake=field("wakeSettings").get(a) as Button;assertTrue(wake.performClick())
            val dlg=ShadowDialog.getLatestDialog() as AlertDialog;assertTrue(dlg.isShowing)
            val input=nodes(dlg.window!!.decorView).filterIsInstance<EditText>().single()
            assertEquals(mac,input.text.toString());val save=dlg.getButton(AlertDialog.BUTTON_POSITIVE)
            input.setText("bad");save.performClick();assertNotNull(input.error);assertTrue(dlg.isShowing)
            val calls=CopyOnWriteArrayList<String>();val persistence:(String)->Unit={calls+=it}
            field("persistWake").set(a,persistence)
            input.setText(manual);save.performClick();await{!dlg.isShowing}
            assertEquals(0,sent);val stored=Pairing.parse(calls.single())
            assertEquals(manual,stored.wakeMac);assertEquals(p.wakeBroadcast,stored.wakeBroadcast);assertTrue(stored.wakeManual);assertEquals(p.pin,stored.pin);assertEquals(p.token,stored.token)
            assertEquals(manual,(field("currentPair").get(a) as Pairing).wakeMac)
        }
    }
    @Test fun manualAddressSurvivesPollingUntilExplicitReturnToAutomatic(){
        val p=pair().withWake(manual,"192.168.10.255",true)
        dashboard(p){a->
            val reading=JSONObject().put("wake_mac",mac).put("wake_broadcast",p.wakeBroadcast)
            status(a,reading);status(a,reading)
            assertNull("Polling must not schedule an overwrite of the user's MAC",field("savingWake").get(a))
            assertEquals(manual,(field("currentPair").get(a) as Pairing).wakeMac)
            val calls=CopyOnWriteArrayList<String>();val persistence:(String)->Unit={calls+=it}
            field("persistWake").set(a,persistence)
            val wake=field("wakeSettings").get(a) as Button;assertTrue(wake.isShown);wake.performClick()
            val dlg=ShadowDialog.getLatestDialog() as AlertDialog;val automatic=dlg.getButton(AlertDialog.BUTTON_NEUTRAL)
            assertTrue(automatic.isShown);assertEquals("Автоматически",automatic.text.toString())
            automatic.performClick();await{!dlg.isShowing}
            assertEquals(mac,Pairing.parse(calls.single()).wakeMac)
            assertFalse((field("currentPair").get(a) as Pairing).wakeManual);assertFalse(wake.isShown)
            status(a,reading.put("wake_mac","02:12:34:56:78:9C"));await{calls.size==2 && field("savingWake").get(a)==null}
            assertEquals("02:12:34:56:78:9C",(field("currentPair").get(a) as Pairing).wakeMac)
        }
    }
    @Test fun legacyFanFieldsDoNotRenderOrChangeDashboardCardHeights(){
        dashboard(pair()){a->
            @Suppress("UNCHECKED_CAST") val fields=field("fields").get(a) as Map<String,TextView>
            val root=a.findViewById<View>(android.R.id.content)
            fun layout(){
                root.measure(View.MeasureSpec.makeMeasureSpec(786,View.MeasureSpec.EXACTLY),View.MeasureSpec.makeMeasureSpec(1700,View.MeasureSpec.EXACTLY))
                root.layout(0,0,root.measuredWidth,root.measuredHeight)
            }
            fun heights()=listOf("cpu","gpu","ram","vram").map{(fields.getValue(it).parent as View).measuredHeight}
            fun noFanViews(){
                assertFalse(nodes(root).any{it is TextView && it.isShown && ("об/мин" in it.text || "Обороты" in it.text || "Вентилятор" in (it.contentDescription?.toString()?:""))})
            }
            val current=JSONObject().put("cpu_percent",17).put("cpu_temp_c",46).put("gpu_percent",32).put("gpu_temp_c",48)
            status(a,current);layout();val baselineHeights=heights();assertTrue(baselineHeights.all{it>0});noFanViews()
            for(value in listOf<Any>(0,1240,JSONObject.NULL,"bad")){
                status(a,JSONObject(current.toString()).put("cpu_fan_rpm",value).put("gpu_fan_rpm",950))
                layout();assertEquals(baselineHeights,heights());noFanViews()
                assertEquals("17%",fields.getValue("cpu").text);assertEquals("46 °C",fields.getValue("cpuHint").text)
                assertEquals("32%",fields.getValue("gpu").text);assertEquals("48 °C",fields.getValue("gpuHint").text)
            }
            assertEquals(setOf("cpu","cpuHint","gpu","gpuHint","ram","ramHint","vram","vramHint"),fields.keys)
            assertEquals(4,(fields.getValue("cpu").parent as ViewGroup).childCount)
            assertEquals(4,(fields.getValue("gpu").parent as ViewGroup).childCount)
            offline(a);noFanViews();assertEquals("—",fields.getValue("cpu").text);assertEquals("Нет данных",fields.getValue("cpuHint").text)
        }
    }
}
