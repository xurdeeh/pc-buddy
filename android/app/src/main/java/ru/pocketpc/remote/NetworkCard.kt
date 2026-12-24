package ru.pocketpc.remote

import android.app.Activity
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.SystemClock
import android.text.SpannableString
import android.text.Spanned
import android.text.style.ForegroundColorSpan
import android.text.style.RelativeSizeSpan
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.TextView
import org.json.JSONObject

/** This view never requests network data. It only renders the existing authenticated PC status. */
@android.annotation.SuppressLint("ViewConstructor")
internal class NetworkCard(private val a:Activity):LinearLayout(a) {
    private var reading:NetworkReading?=null
    private val expire=Runnable{bind(null)}
    private val adapter=label("",12,Signal.muted)
    private val download=label("",20,Signal.fg,true)
    private val upload=label("",20,Signal.fg,true)
    private fun d(n:Int)=(n*resources.displayMetrics.density+.5f).toInt()
    private fun label(s:String,size:Int,color:Int,bold:Boolean=false)=TextView(a).apply{
        text=s;textSize=size.toFloat();setTextColor(color);includeFontPadding=false
        if(bold)typeface=Typeface.create("sans-serif-medium",Typeface.NORMAL)
    }
    init{
        orientation=VERTICAL;visibility=GONE
        setPadding(d(14),d(12),d(14),d(12))
        background=GradientDrawable().apply{setColor(Signal.tile);cornerRadius=d(16).toFloat();setStroke(d(1),Signal.border)}
        val head=LinearLayout(a).apply{orientation=HORIZONTAL;gravity=Gravity.CENTER_VERTICAL}
        head.addView(label(a.getString(R.string.network_speed),15,Signal.fg,true).apply{isAccessibilityHeading=true},LayoutParams(0,-2,1f))
        head.addView(adapter,LayoutParams(-2,-2).apply{marginStart=d(8)});addView(head)
        val rows=LinearLayout(a).apply{orientation=HORIZONTAL;isBaselineAligned=false}
        fun cell(title:Int,value:TextView)=LinearLayout(a).apply{
            orientation=VERTICAL;addView(label(a.getString(title),12,Signal.muted))
            addView(value,LayoutParams(-1,-2).apply{topMargin=d(4)})
        }
        rows.addView(cell(R.string.network_download,download),LayoutParams(0,-2,1f))
        rows.addView(View(a).apply{setBackgroundColor(Signal.border);importantForAccessibility=IMPORTANT_FOR_ACCESSIBILITY_NO},
            LayoutParams(d(1),-1).apply{marginStart=d(8);marginEnd=d(8)})
        rows.addView(cell(R.string.network_upload,upload),LayoutParams(0,-2,1f))
        addView(rows,LayoutParams(-1,-2).apply{topMargin=d(12)})
    }
    fun render(status:JSONObject?,sampledAt:Long){
        removeCallbacks(expire)
        val age=SystemClock.elapsedRealtime()-sampledAt
        val current=if(age in 0 until QuickApps.MAX_AGE_MS)NetworkReading.from(status)else null
        bind(current)
        if(current!=null)postDelayed(expire,QuickApps.MAX_AGE_MS-age)
    }
    fun pause(){removeCallbacks(expire);bind(null)}
    override fun onDetachedFromWindow(){pause();super.onDetachedFromWindow()}
    private fun bind(next:NetworkReading?){
        if(reading==next)return
        reading=next
        if(next==null){
            adapter.text="";download.text="";upload.text="";visibility=GONE;return
        }
        visibility=VISIBLE;adapter.text=if(next.kind=="ethernet")"Ethernet" else "Wi-Fi"
        rate(download,"↓",Signal.soft,RateLabel.format(next.downloadBps))
        rate(upload,"↑",Signal.blue,RateLabel.format(next.uploadBps))
    }
    private fun rate(view:TextView,arrow:String,color:Int,label:RateLabel){
        val s=SpannableString("$arrow ${label.text}")
        s.setSpan(ForegroundColorSpan(color),0,1,Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        s.setSpan(RelativeSizeSpan(.68f),s.length-label.unit.length,s.length,Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        view.text=s
    }
}
