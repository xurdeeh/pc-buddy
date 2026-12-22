package ru.pocketpc.remote

import android.content.Context
import android.graphics.*
import android.graphics.drawable.*
import android.os.SystemClock
import android.view.View
import org.json.JSONObject
import kotlin.math.*

internal object Signal {
    val bg=Color.rgb(5,7,13); val tile=Color.rgb(12,15,23); val border=Color.rgb(38,42,55)
    val fg=Color.rgb(245,245,251); val muted=Color.rgb(169,171,190)
    val purple=Color.rgb(194,105,251); val blue=Color.rgb(78,155,255); val soft=Color.rgb(199,156,255)
    val green=Color.rgb(44,225,155); val red=Color.rgb(255,116,132)
    fun surface(context:Context,r:Float,fill:Int,outline:Boolean=false):Drawable {
        val den=context.resources.displayMetrics.density
        fun inner(rad:Float,c:Int)=GradientDrawable().apply{cornerRadius=rad*den;setColor(c)}
        if(!outline)return inner(r,fill)
        val outer=GradientDrawable(GradientDrawable.Orientation.LEFT_RIGHT,intArrayOf(purple,blue)).apply{cornerRadius=r*den}
        return LayerDrawable(arrayOf(outer,inner(r-1f,fill))).apply{val edge=(1.35f*den).roundToInt().coerceAtLeast(1);setLayerInset(1,edge,edge,edge,edge)}
    }
}
internal enum class Mood(val title:String){ WAIT("Ждём данные"), NORMAL("Всё в норме"), IDLE("Отдыхаю"), LOAD("Под нагрузкой"), HOT("Горячо!"), OFFLINE("Нет связи") }
internal fun gpuStale(j:JSONObject)=(j.opt("gpu_sample_age_ms") as? Number)?.toLong()?.let{it>=10_000L}==true
internal fun moodFor(j:JSONObject):Mood{
    fun n(k:String)=(j.opt(k) as? Number)?.toDouble()?.takeIf{it.isFinite()&&it>=0.0}
    val cpu=n("cpu_percent");val stale=gpuStale(j);val gpu=if(stale)null else n("gpu_percent");val ct=n("cpu_temp_c");val gt=if(stale)null else n("gpu_temp_c")
    return when{ cpu==null && gpu==null && ct==null && gt==null ->Mood.WAIT
        (ct?:0.0)>=85.0 || (gt?:0.0)>=85.0 ->Mood.HOT
        (cpu?:0.0)>=75.0 || (gpu?:0.0)>=75.0 ->Mood.LOAD
        cpu!=null && gpu!=null && cpu<12.0 && gpu<12.0 ->Mood.IDLE
        else ->Mood.NORMAL }
}
// Pixel face: two compact arcs of dots and a three-dot mouth. Only animates while visible.
internal class SignalFace(context:Context):View(context){
    private val paint=Paint(Paint.ANTI_ALIAS_FLAG)
    var mood=Mood.WAIT
        set(v){if(field!=v){field=v;shade();contentDescription=v.title;invalidate()}}
    private val origin=SystemClock.uptimeMillis()
    init{importantForAccessibility=IMPORTANT_FOR_ACCESSIBILITY_NO}
    private fun shade(){val w=width.toFloat();if(w<=0f)return
        val c1=if(mood==Mood.HOT)Signal.red else if(mood==Mood.OFFLINE)Signal.muted else Signal.soft
        val c2=if(mood==Mood.HOT)Color.rgb(255,170,114) else if(mood==Mood.OFFLINE)Signal.muted else Signal.blue
        paint.shader=LinearGradient(w*.07f,0f,w*.96f,0f,c1,c2,Shader.TileMode.CLAMP)
    }
    override fun onSizeChanged(w:Int,h:Int,oldw:Int,oldh:Int){super.onSizeChanged(w,h,oldw,oldh);shade()}
    override fun onDraw(canvas:Canvas){
        val w=width.toFloat();val h=height.toFloat();if(w<=0||h<=0)return
        val now=SystemClock.uptimeMillis()-origin
        val motion=android.animation.ValueAnimator.areAnimatorsEnabled()
        val blink=motion && now%4380L in 4210L..4379L
        val breathing=if(motion && mood!=Mood.OFFLINE) sin(now/850.0).toFloat() else 0f
        val sl=w/78f;val cx=w*.5f;val cy=h*.50f+breathing*.65f*sl
        for(side in 0..1)for(i in -3..3){
            val eye=if(side==0)-1f else 1f
            val u=i/3f;val x=cx+eye*19f*sl+i*2.7f*sl
            val y=when{
                blink || mood==Mood.OFFLINE -> 0f
                mood==Mood.IDLE -> 1.8f*(1-u*u)
                mood==Mood.LOAD -> -eye*u*2.8f-1f
                mood==Mood.HOT -> eye*u*2.8f
                else -> -4.4f*(1-u*u)
            }
            canvas.drawCircle(x,cy+y*sl,1.9f*sl,paint)
        }
        for(i in -2..2){val u=i/2f;val y=when(mood){Mood.HOT-> -2f*(1-u*u);Mood.LOAD->0f;Mood.OFFLINE,Mood.IDLE->.6f;else -> 2.4f*(1-u*u)}
            canvas.drawCircle(cx+i*2.45f*sl,cy+(6+y)*sl,1.6f*sl,paint)}
        if(motion && mood!=Mood.OFFLINE && isShown && windowVisibility==VISIBLE)postInvalidateDelayed(115L)
    }
}
internal class SignalMeter(context:Context):View(context){
    private val p=Paint(Paint.ANTI_ALIAS_FLAG);private val fill=Paint(Paint.ANTI_ALIAS_FLAG);private fun shade(){val x=width*value;fill.shader=if(x<=0f)null else LinearGradient(0f,0f,x.coerceAtLeast(1f),0f,Signal.purple,Signal.soft,Shader.TileMode.CLAMP)}
    override fun onSizeChanged(w:Int,h:Int,oldw:Int,oldh:Int){super.onSizeChanged(w,h,oldw,oldh);shade()}
    var value=0f
        set(v){val f=v.coerceIn(0f,1f);if(field!=f){field=f;shade();invalidate()}}
    override fun onDraw(c:Canvas){val w=width.toFloat();val h=height.toFloat();if(w==0f||h==0f)return
        p.color=Color.rgb(36,39,55);c.drawRoundRect(0f,0f,w,h,h/2,h/2,p)
        if(value>0f){val x=w*value;c.drawRoundRect(0f,0f,x,h,h/2,h/2,fill)}
    }
}
