package ru.pocketpc.remote

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.TextView
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.net.URL
import java.security.cert.Certificate
import java.util.Base64
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import javax.net.ssl.HttpsURLConnection

@RunWith(RobolectricTestRunner::class)
@Config(sdk=[29,34])
class Audit123ScreenTest {
    @org.junit.Before fun excludeLiveFeedFromOfficialBuildFixtures(){
        org.robolectric.RuntimeEnvironment.getApplication().getSharedPreferences("global_releases_v1",0)
            .edit().putLong("last",System.currentTimeMillis()).commit()
    }
    private fun field(a:MainActivity,key:String)=MainActivity::class.java.getDeclaredField(key).apply{isAccessible=true}
    private fun call(a:MainActivity,key:String,vararg args:Pair<Class<*>,Any>){
        MainActivity::class.java.getDeclaredMethod(key,*args.map{it.first}.toTypedArray()).apply{isAccessible=true}.invoke(a,*args.map{it.second}.toTypedArray())
    }
    private fun pair():Pairing {
        val j=JSONObject().put("url","https://192.168.213.2:47823").put("sha256","1".repeat(64)).put("token","2".repeat(64))
        return Pairing.parse("pcr1:"+Base64.getUrlEncoder().withoutPadding().encodeToString(j.toString().toByteArray()))
    }
    private fun fake(u:URL,result:()->Int)=object:HttpsURLConnection(u){
        override fun getResponseCode()=result()
        override fun getInputStream()="""{"ok":true,"pc_name":"Test PC"}""".byteInputStream()
        override fun getOutputStream()=java.io.ByteArrayOutputStream()
        override fun connect(){};override fun disconnect(){};override fun usingProxy()=false
        override fun getCipherSuite()="TLS";override fun getLocalCertificates():Array<Certificate>?=null
        override fun getServerCertificates():Array<Certificate> = emptyArray()
    }
    private fun awaitUi(check:()->Boolean) {
        repeat(300){shadowOf(Looper.getMainLooper()).idle();if(check())return;Thread.sleep(8)}
        assertTrue("UI did not reach expected state",check())
    }
    private fun texts(v:View):List<String> = when(v){
        is TextView -> listOf(v.text.toString())
        is ViewGroup -> (0 until v.childCount).flatMap{texts(v.getChildAt(it))}
        else -> emptyList()
    }
    @Test fun aJobWithdrawalWhileVisibleRevokesTheTapButNotALanAlternative(){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get();val p=pair()
        val pub=a.getSharedPreferences("global_releases_v1",0);val lan=a.getSharedPreferences("update_checks",0)
        val publicInfo=UpdateInfo("1.9.9",99,"a".repeat(64),3);val lanInfo=UpdateInfo("1.9.8",98,"b".repeat(64),3)
        val paints=(field(a,"updateNotice").get(a) as UpdateNotice).action
        val prepared=AtomicInteger()
        a.publicOffersEnabled={true};a.prepareInstaller={prepared.incrementAndGet();null}
        field(a,"currentPair").set(a,p)
        val root=AppUpdate.dir(a);root.mkdirs()
        val testFiles=listOf(AppUpdate.ready(a,publicInfo),AppUpdate.ready(a,lanInfo))
        try{
            testFiles.forEach{it.writeText("abc")}
            for(withFallback in listOf(false,true)){
                lan.edit().putString("offer_"+p.pin,if(withFallback)lanInfo.json().toString() else null).commit()
                GlobalRelease.saveOffer(pub,publicInfo,System.currentTimeMillis())
                awaitUi{paints.isShown && paints.contentDescription?.toString()?.endsWith(publicInfo.version)==true}
                // Same publication operation as the JobService. Tap before allowing the UI observer
                // to repaint. No pause/resume, no real APK launch and no silent fallback selection.
                GlobalRelease.saveOffer(pub,null,System.currentTimeMillis());paints.performClick()
                awaitUi{if(withFallback)paints.isShown && paints.contentDescription?.toString()?.endsWith(lanInfo.version)==true else !paints.isShown}
                val drained=CountDownLatch(1)
                (field(a,"updateWorker").get(a) as java.util.concurrent.ExecutorService).execute{drained.countDown()}
                assertTrue(drained.await(3,TimeUnit.SECONDS));shadowOf(Looper.getMainLooper()).idle()
                assertEquals(0,prepared.get());assertNull(org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog())
            }
            // Background withdrawal alone also removes the foreground banner without a tap.
            lan.edit().remove("offer_"+p.pin).commit();GlobalRelease.saveOffer(pub,publicInfo,System.currentTimeMillis())
            awaitUi{paints.contentDescription?.toString()?.endsWith(publicInfo.version)==true};GlobalRelease.saveOffer(pub,null,System.currentTimeMillis())
            awaitUi{!paints.isShown}
            // A job can also withdraw while file/package validation is in flight.
            a.prepareInstaller={prepared.incrementAndGet();GlobalRelease.saveOffer(pub,null,System.currentTimeMillis());null}
            GlobalRelease.saveOffer(pub,publicInfo,System.currentTimeMillis())
            awaitUi{paints.isShown && paints.contentDescription?.toString()?.endsWith(publicInfo.version)==true}
            paints.performClick();awaitUi{!paints.isShown && prepared.get()==1}
            assertNull(org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog())
        }finally{testFiles.forEach{it.delete()};ctl.pause().stop().destroy()}
    }
    @Test @Config(sdk=[34]) fun repeatedInstallTapsHaveOneHandoffAndDoNotSurviveRecreation() {
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup()
        val a=ctl.get(); val count=AtomicInteger()
        val pub=a.getSharedPreferences("global_releases_v1",0)
        val info=UpdateInfo("2.0.0",20,"c".repeat(64),3)
        val file=AppUpdate.ready(a,info)
        val began=CountDownLatch(1); val proceed=CountDownLatch(1)
        val oldWork=CountDownLatch(1); val destroyGate=CountDownLatch(1)
        var destroyed=false
        try {
            a.publicOffersEnabled={true}; file.parentFile!!.mkdirs(); file.writeText("abc")
            val tap=(field(a,"updateNotice").get(a) as UpdateNotice).action
            GlobalRelease.saveOffer(pub,info,System.currentTimeMillis())
            awaitUi{tap.isShown && tap.isEnabled}
            a.prepareInstaller={count.incrementAndGet();began.countDown();check(proceed.await(4,TimeUnit.SECONDS));null}
            tap.performClick();tap.performClick()
            assertTrue(began.await(2,TimeUnit.SECONDS));assertFalse(tap.isEnabled)
            proceed.countDown()
            awaitUi{org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog()?.isShowing==true}
            val dlg=org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog()!!
            tap.performClick();assertEquals(1,count.get())
            dlg.cancel();awaitUi{tap.isEnabled}

            val simulated=android.content.Intent(a,QrActivity::class.java) // Robolectric records this; never launched.
            a.prepareInstaller={count.incrementAndGet();simulated}
            tap.performClick();tap.performClick()
            awaitUi{shadowOf(a).peekNextStartedActivity()!=null}
            assertEquals(simulated.component,shadowOf(a).nextStartedActivity.component)
            assertNull(shadowOf(a).nextStartedActivity); assertEquals(2,count.get())
            ctl.pause().resume();awaitUi{tap.isEnabled && tap.isShown}

            a.prepareInstaller={
                count.incrementAndGet();oldWork.countDown()
                try { destroyGate.await(4,TimeUnit.SECONDS) } catch (_:InterruptedException) { }
                simulated
            }
            tap.performClick(); assertTrue(oldWork.await(2,TimeUnit.SECONDS))
            ctl.pause().stop().destroy();destroyed=true;destroyGate.countDown()
            val oldWorker=field(a,"updateWorker").get(a) as java.util.concurrent.ExecutorService
            assertTrue(oldWorker.awaitTermination(3,TimeUnit.SECONDS))
            val replacement=Robolectric.buildActivity(MainActivity::class.java).setup()
            try {
                val fresh=replacement.get(); fresh.publicOffersEnabled={true}; call(fresh,"refreshOffers")
                val next=(field(fresh,"updateNotice").get(fresh) as UpdateNotice).action
                awaitUi{next.isShown && next.isEnabled}
                assertNull(shadowOf(fresh).nextStartedActivity);assertEquals(3,count.get())
            } finally { replacement.pause().stop().destroy() }
        } finally {
            proceed.countDown();destroyGate.countDown(); if(!destroyed)ctl.pause().stop().destroy();file.delete()
        }
    }
    @Test fun dashboardRetriesOfflineThenKeepsPollingWithoutTapsUntilPaused(){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get();val p=pair()
        val reads=AtomicInteger()
        val remote=RemoteApi(p){u->fake(u){if(u.path!="/api/status")404 else if(reads.incrementAndGet()==1)503 else 200}}
        try{
            field(a,"currentPair").set(a,p);field(a,"api").set(a,remote);call(a,"dashboard")
            ctl.pause().resume()
            val retry=field(a,"retryTop").get(a) as Button
            awaitUi{reads.get()==1 && retry.isShown}
            val looper=shadowOf(Looper.getMainLooper())
            looper.idleFor(6500,TimeUnit.MILLISECONDS)
            awaitUi{reads.get()==2 && !retry.isShown && (field(a,"badge").get(a) as TextView).text=="В сети"}
            looper.idleFor(4000,TimeUnit.MILLISECONDS)
            awaitUi{reads.get()==3 && !(field(a,"pollRunning").get(a) as Boolean)}
            ctl.pause()
            looper.idleFor(10,TimeUnit.SECONDS)
            assertEquals(3,reads.get())
        }finally{if(field(a,"active").get(a)==true)ctl.pause();ctl.stop().destroy()}
    }
    @Test fun rapidReconnectCoalescesAndPrepareErrorsAreVisible(){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get();val p=pair()
        val before=CountDownLatch(1);val release=CountDownLatch(1);val reads=AtomicInteger();val prepares=AtomicInteger()
        val remote=RemoteApi(p){u->fake(u){when(u.path){
            "/api/status"->{if(reads.incrementAndGet()==1){before.countDown();check(release.await(4,TimeUnit.SECONDS))};200}
            "/api/action/prepare"->{prepares.incrementAndGet();409}
            else->404
        }}}
        try{
            field(a,"currentPair").set(a,p);field(a,"api").set(a,remote);call(a,"dashboard")
            val fixture=JSONObject("""{"cpu_percent":4,"gpu_percent":99,"gpu_temp_c":95,"gpu_sample_age_ms":11000,"apps":[{"id":"calculator","name":"Калькулятор"},{"id":"notepad","name":"Блокнот"}]}""")
            call(a,"update",JSONObject::class.java to fixture)
            val labels=texts(a.findViewById(android.R.id.content));assertFalse("Калькулятор" in labels || "Блокнот" in labels);assertTrue("Данные устарели" in labels);assertFalse(Mood.HOT.title in labels)
            call(a,"offline",String::class.java to "Нет связи",Boolean::class.javaPrimitiveType!! to true)
            val retry=field(a,"retryTop").get(a) as Button
            assertTrue(retry.isShown)
            repeat(12){retry.performClick()};assertTrue(before.await(2,TimeUnit.SECONDS));assertEquals(1,reads.get())
            release.countDown();awaitUi{reads.get()==2 && !(field(a,"pollRunning").get(a) as Boolean)}
            for((idx,key) in listOf("lock","shutdown").withIndex()){
                (field(a,key).get(a) as Button).performClick()
                val status=field(a,"status").get(a) as TextView
                awaitUi{prepares.get()==idx+1 && status.visibility==View.VISIBLE && status.text.contains("Подтверждение истекло")}
                assertEquals(View.ACCESSIBILITY_LIVE_REGION_POLITE,status.accessibilityLiveRegion)
                call(a,"update",JSONObject::class.java to fixture)
            }
            assertEquals(2,reads.get());assertEquals(2,prepares.get())
        }finally{release.countDown();ctl.pause().stop().destroy()}
    }
    @Test @Config(sdk=[35],qualifiers="w700dp-h360dp-land") fun qrHasAccessibleManualExitInLandscape(){
        org.robolectric.RuntimeEnvironment.setFontScale(1.7f)
        val ctl=Robolectric.buildActivity(QrActivity::class.java).create().start().visible()
        try{
            val a=ctl.get();val all=texts(a.findViewById(android.R.id.content))
            assertTrue("Ввести код вручную" in all)
            assertNotEquals(android.content.pm.ActivityInfo.SCREEN_ORIENTATION_PORTRAIT,a.requestedOrientation)
            val root=a.findViewById<ViewGroup>(android.R.id.content)
            val frame=root.getChildAt(0) as ViewGroup
            val exit=(0 until frame.childCount).map{frame.getChildAt(it)}.filterIsInstance<Button>().single()
            assertTrue(exit.isShown);assertTrue(exit.performClick());assertTrue(a.isFinishing)
        }finally{ctl.stop().destroy();org.robolectric.RuntimeEnvironment.setFontScale(1f)}
    }
}
