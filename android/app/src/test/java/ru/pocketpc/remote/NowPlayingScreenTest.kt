package ru.pocketpc.remote

import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk=[34],qualifiers="w320dp-h640dp-xhdpi")
class NowPlayingScreenTest {
    private fun call(a:MainActivity,key:String,vararg args:Pair<Class<*>,Any>){
        MainActivity::class.java.getDeclaredMethod(key,*args.map{it.first}.toTypedArray()).also{it.isAccessible=true}.invoke(a,*args.map{it.second}.toTypedArray())
    }
    private fun nodes(v:View):List<View> = listOf(v)+if(v is ViewGroup)(0 until v.childCount).flatMap{nodes(v.getChildAt(it))}else emptyList()
    @Test fun noReservedSpaceWhenHiddenAndLongHeadingsFitOnNarrowScreen(){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get()
        try{
            call(a,"dashboard");val root=a.findViewById<View>(android.R.id.content)
            val s=JSONObject("""{"ok":true,"capabilities":{"media":true}}""")
            fun update(){
                call(a,"update",JSONObject::class.java to s)
                root.measure(View.MeasureSpec.makeMeasureSpec(640,View.MeasureSpec.EXACTLY),View.MeasureSpec.makeMeasureSpec(1280,View.MeasureSpec.EXACTLY))
                root.layout(0,0,640,1280)
            }
            fun buttonY():Int {val xy=IntArray(2);nodes(root).first{it.contentDescription=="Следующий трек"}.getLocationInWindow(xy);return xy[1]}
            update();val base=buttonY();val card=nodes(root).filterIsInstance<NowPlayingCard>().single()
            assertEquals(View.GONE,card.visibility)
            s.put("now_playing",JSONObject().put("title","Длинное название ".repeat(18)).put("artist","Очень длинное имя ".repeat(18)).put("state","paused"))
            update();assertTrue(buttonY()>base);assertTrue(card.width<=root.width)
            for(label in nodes(card).filterIsInstance<TextView>().take(2)){assertEquals(1,label.maxLines);assertEquals(android.text.TextUtils.TruncateAt.END,label.ellipsize)}
            val art=nodes(card).filterIsInstance<android.widget.ImageView>().single()
            assertEquals(android.widget.ImageView.ScaleType.CENTER,art.scaleType);assertNotNull(art.drawable)
            s.put("now_playing",JSONObject.NULL);update();assertEquals(base,buttonY());assertEquals(View.GONE,card.visibility)
        }finally{ctl.pause().stop().destroy()}
    }
    @Test fun changingPlaybackAndOfflineAreReflectedInTheRealDashboard(){
        val ctl=Robolectric.buildActivity(MainActivity::class.java).setup();val a=ctl.get()
        try{
            call(a,"dashboard");val root=a.findViewById<View>(android.R.id.content)
            fun shown(label:String)=nodes(root).firstOrNull{it.isShown && (it.contentDescription==label || it is TextView && it.text.toString()==label)}
            val s=JSONObject("""{"ok":true,"capabilities":{"media":true}}""")
            fun update()=call(a,"update",JSONObject::class.java to s)
            update();assertNull(shown("Night Drive"));assertNotNull(shown("Воспроизведение или пауза"))
            val track=JSONObject("""{"title":"Night Drive","artist":"Neon Waves","state":"playing"}""")
            s.put("now_playing",track);update()
            assertNotNull("Track title must appear below the volume slider",shown("Night Drive"))
            assertNotNull(shown("Neon Waves"));assertNotNull(shown("Воспроизводится"));assertNotNull(shown("Приостановить"))
            track.put("state","paused");update();assertNotNull(shown("Пауза"));assertNotNull(shown("Воспроизвести"))
            track.put("state","stopped");update();assertNotNull(shown("Остановлено"));assertNotNull(shown("Воспроизвести"))
            track.put("state","unknown");update();assertNotNull(shown("Состояние неизвестно"));assertNotNull(shown("Воспроизведение или пауза"))
            s.remove("now_playing");update();assertNull(shown("Night Drive"));assertNotNull(shown("Воспроизведение или пауза"))
            track.put("state","paused")
            s.put("now_playing",track);update()
            call(a,"offline",String::class.java to "Нет связи",Boolean::class.javaPrimitiveType!! to true)
            assertNull(shown("Night Drive"));assertNull(shown("Воспроизвести"))
        } finally {ctl.pause().stop().destroy()}
    }
}
