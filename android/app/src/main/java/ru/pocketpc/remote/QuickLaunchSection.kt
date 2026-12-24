package ru.pocketpc.remote

import android.app.Activity
import android.content.res.ColorStateList
import android.graphics.Typeface
import android.graphics.drawable.RippleDrawable
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView

/** Rebind only when the allow-list changes, not on every status/volume refresh. */
@android.annotation.SuppressLint("ViewConstructor")
internal class QuickLaunchSection(private val a:Activity,private val onApp:(QuickApp)->Unit):LinearLayout(a) {
    private var entries:List<QuickApp> = emptyList()
    private val tiles=mutableListOf<Button>()
    private val grid=LinearLayout(a).apply{orientation=VERTICAL}
    private fun d(n:Int)=(n*resources.displayMetrics.density+.5f).toInt()
    init {
        orientation=VERTICAL;visibility=GONE
        setPadding(0,d(16),0,0)
        fun line()=View(a).apply{setBackgroundColor(Signal.border)}
        addView(line(),LayoutParams(-1,d(1)))
        addView(TextView(a).apply{
            setText(R.string.quick_heading);setTextColor(Signal.fg);textSize=17f
            typeface=Typeface.create("sans-serif-medium",Typeface.NORMAL);isAccessibilityHeading=true
        },LayoutParams(-1,-2).apply{topMargin=d(12)})
        addView(TextView(a).apply{
            setText(R.string.quick_subtitle);setTextColor(Signal.muted);textSize=13f
        },LayoutParams(-1,-2).apply{topMargin=d(3)})
        addView(grid)
        addView(line(),LayoutParams(-1,d(1)).apply{topMargin=d(14)})
    }
    fun bind(apps:List<QuickApp>,enabled:Boolean){
        if(entries!=apps){
            entries=apps;tiles.clear();grid.removeAllViews()
            for(group in apps.chunked(3)){
                val row=LinearLayout(a).apply{orientation=HORIZONTAL;isBaselineAligned=false}
                grid.addView(row,LayoutParams(-1,-2).apply{topMargin=d(8)})
                for(i in 0..2){
                    val app=group.getOrNull(i)
                    val view=if(app==null)View(a).apply{importantForAccessibility=IMPORTANT_FOR_ACCESSIBILITY_NO}
                        else tile(app).also{tiles+=it}
                    row.addView(view,LayoutParams(0,if(app==null)1 else -1,1f).apply{if(i>0)marginStart=d(8)})
                }
            }
        }
        visibility=if(entries.isEmpty())GONE else VISIBLE
        for(b in tiles){b.isEnabled=enabled;b.alpha=if(enabled)1f else .55f}
    }
    private fun tile(app:QuickApp)=Button(a).apply {
        text=app.name;contentDescription=a.getString(R.string.quick_launch_action,app.name);isAllCaps=false
        textSize=13f;setTextColor(Signal.fg);gravity=Gravity.CENTER;maxLines=2;ellipsize=TextUtils.TruncateAt.END
        minWidth=0;minimumWidth=0;minHeight=d(62);minimumHeight=d(62);setPadding(d(4),d(8),d(4),d(7))
        background=RippleDrawable(ColorStateList.valueOf(0x446a57af),android.graphics.drawable.GradientDrawable().apply{
            setColor(Signal.tile);cornerRadius=d(14).toFloat();setStroke(d(1),Signal.border)
        },null)
        val icon=when(app.icon){"browser"->R.drawable.ic_quick_browser;"game"->R.drawable.ic_quick_game;"music"->R.drawable.ic_music_note;else->R.drawable.ic_quick_app}
        val glyph=a.getDrawable(icon)?.mutate()?.apply{setTint(Signal.soft);setBounds(0,0,d(20),d(20))}
        setCompoundDrawablesRelative(null,glyph,null,null);compoundDrawablePadding=d(4)
        setOnClickListener{if(isEnabled && app in entries)onApp(app)}
    }
}
