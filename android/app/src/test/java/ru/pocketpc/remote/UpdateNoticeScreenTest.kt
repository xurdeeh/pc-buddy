package ru.pocketpc.remote

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Insets
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.widget.LinearLayout
import android.widget.ScrollView
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File

@RunWith(RobolectricTestRunner::class)
@Config(sdk=[34],qualifiers="en-rUS-w393dp-h852dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class UpdateNoticeScreenTest {
    private val klass=MainActivity::class.java
    private fun get(a:MainActivity,key:String)=klass.getDeclaredField(key).let{it.isAccessible=true;requireNotNull(it.get(a))}
    private fun invoke(a:MainActivity,key:String){klass.getDeclaredMethod(key).let{it.isAccessible=true;it.invoke(a)}}
    private fun layout(v:View,w:Int,h:Int){
        v.measure(View.MeasureSpec.makeMeasureSpec(w,View.MeasureSpec.EXACTLY),View.MeasureSpec.makeMeasureSpec(h,View.MeasureSpec.EXACTLY))
        v.layout(0,0,w,h)
    }
    private fun capture(v:View,name:String){
        val b=Bitmap.createBitmap(v.width,v.height,Bitmap.Config.ARGB_8888);v.draw(Canvas(b))
        val f=File("build/qa-screens",name+".png");f.parentFile!!.mkdirs()
        f.outputStream().use{assertTrue(b.compress(Bitmap.CompressFormat.PNG,90,it))}
    }

    @Test fun bottomNoticeMatchesApprovedLayout(){verifyLayout(393,814,1f,"1.2.5","11-bottom-dashboard")}
    @Test @Config(sdk=[34],qualifiers="en-rUS-w320dp-h568dp-xhdpi")
    fun narrowLayoutKeepsLongVersionAccessible(){verifyLayout(320,540,2f,"1."+"1234567890".repeat(3)+"12345678","12-bottom-narrow")}
    @Test @Config(sdk=[34],qualifiers="en-rUS-w640dp-h320dp-land-xhdpi")
    fun landscapeCanStillReachLastButton(){verifyLayout(640,320,1.8f,"1.2.5","13-bottom-landscape")}

    private fun verifyLayout(widthDp:Int,heightDp:Int,scale:Float,version:String,file:String) {
        RuntimeEnvironment.setFontScale(scale)
        val ctl=Robolectric.buildActivity(klass).create().start().visible()
        val a=ctl.get();val offers=get(a,"offers") as UpdateOffers
        val offer=UpdateInfo(version,8,"a".repeat(64),3)
        val root=a.findViewById<ViewGroup>(android.R.id.content)
        fun dp(n:Int)=(n*a.resources.displayMetrics.density+0.5f).toInt()
        fun measure()=layout(root,dp(widthDp),dp(heightDp))
        try {
            for(paired in listOf(false,true)){
                if(paired){
                    // The newly inflated screen restores a ready offer before receiving a metric tick.
                    invoke(a,"dashboard")
                    assertEquals(View.VISIBLE,(get(a,"updateNotice") as View).visibility)
                    klass.getDeclaredField("globalAgainAt").let { it.isAccessible=true; it.setLong(a,Long.MAX_VALUE) }
                    val sample=JSONObject("""{"pc_name":"Домашний ПК","cpu_percent":17,"cpu_temp_c":46,"gpu_percent":32,"gpu_temp_c":48,"volume_percent":42,"muted":false,"ram_used_bytes":11489037516,"ram_total_bytes":34359738368,"vram_used_bytes":3865470566,"vram_total_bytes":12884901888}""")
                    klass.getDeclaredMethod("update",JSONObject::class.java).let{it.isAccessible=true;it.invoke(a,sample)}
                }
                val panel=root.getChildAt(0) as LinearLayout
                val scroll=get(a,"screenScroll") as ScrollView
                val bar=get(a,"updateNotice") as UpdateNotice
                offers.set(AppUpdate.Source.PUBLIC,null); invoke(a,"renderUpdate");measure()
                assertEquals(View.GONE,bar.visibility);assertEquals(0,scroll.paddingBottom)
                val without=scroll.height
                assertEquals(panel.height-panel.paddingTop-panel.paddingBottom,without)

                offers.set(AppUpdate.Source.PUBLIC,offer);invoke(a,"renderUpdate");measure()
                assertTrue(scroll.paddingBottom>0);assertTrue(bar.isShown)
                assertEquals(scroll.bottom,bar.top)
                assertEquals(panel.height-panel.paddingBottom-dp(16),bar.bottom)
                assertEquals(without,scroll.height+bar.height+dp(16))
                assertTrue(bar.width<=dp(480));assertTrue(bar.action.width>=dp(48) && bar.action.height>=dp(48))
                assertTrue(bar.versionLabel.width>0 && bar.versionLabel.right<=bar.action.left)
                assertTrue(bar.versionLabel.lineCount in 1..2)
                assertEquals("Обновить",bar.action.text.toString())
                assertEquals("Установить обновление "+version,bar.action.contentDescription.toString())
                assertEquals("Новая версия "+version,bar.versionLabel.contentDescription.toString())
                assertTrue(bar.action.isClickable && bar.action.isFocusable)
                if(paired || scale==1f)capture(root,if(paired)file else "14-bottom-pairing")

                val page=get(a,"page") as LinearLayout
                scroll.scrollTo(0,page.height)
                val last=(0 until page.childCount).map{page.getChildAt(it)}.last{it.visibility==View.VISIBLE}
                assertTrue(last.bottom-scroll.scrollY<=scroll.height)
                offers.set(AppUpdate.Source.PUBLIC,null);invoke(a,"renderUpdate");measure()
                assertEquals(View.GONE,bar.visibility);assertEquals(0,scroll.paddingBottom);assertEquals(without,scroll.height)
                if(!paired){offers.set(AppUpdate.Source.PUBLIC,offer);invoke(a,"renderUpdate")}
            }
        }finally{ctl.stop().destroy();RuntimeEnvironment.setFontScale(1f)}
    }
    @Test fun noticeHonoursInsetsWithoutCountingThemTwice(){
        val ctl=Robolectric.buildActivity(klass).create().start().visible()
        try {
            val a=ctl.get()
            val root=a.findViewById<ViewGroup>(android.R.id.content)
            val layoutRoot=root.getChildAt(0) as LinearLayout
            (get(a,"offers") as UpdateOffers).set(AppUpdate.Source.PUBLIC,UpdateInfo("1.2.5",8,"a".repeat(64),3));invoke(a,"renderUpdate")
            val bar=get(a,"updateNotice") as UpdateNotice
            for(bottom in listOf(36,260,36)){
                val builder=WindowInsets.Builder()
                    .setInsets(WindowInsets.Type.navigationBars(),Insets.of(12,0,18,36))
                    .setInsets(WindowInsets.Type.statusBars(),Insets.of(0,40,0,0))
                    .setInsets(WindowInsets.Type.ime(),Insets.of(0,0,0,bottom))
                layoutRoot.dispatchApplyWindowInsets(builder.build())
                layout(layoutRoot,786,1628)
                assertEquals(12,layoutRoot.paddingLeft);assertEquals(18,layoutRoot.paddingRight);assertEquals(40,layoutRoot.paddingTop)
                assertEquals(bottom,layoutRoot.paddingBottom);assertEquals(1628-bottom-32,bar.bottom)
                assertEquals((get(a,"screenScroll") as View).bottom,bar.top)
            }
        }finally{ctl.stop().destroy()}
    }
}
