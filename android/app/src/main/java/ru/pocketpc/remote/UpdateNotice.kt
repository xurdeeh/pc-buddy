package ru.pocketpc.remote

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.InsetDrawable
import android.graphics.drawable.RippleDrawable
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import kotlin.math.roundToInt

/** A fixed, secondary update action. Its parent reserves measured space, including at large font sizes. */
internal class UpdateNotice(context:Context):LinearLayout(context) {
    private fun dp(value:Int)=(value*resources.displayMetrics.density).roundToInt()
    private fun surface(fill:Int,radius:Int,border:Int?=null)=GradientDrawable().apply {
        setColor(fill);cornerRadius=dp(radius).toFloat();border?.let{setStroke(dp(1),it)}
    }
    private val tight=resources.configuration.let { it.screenWidthDp<=360 && it.fontScale>=1.5f }
    private val medium=Typeface.create("sans-serif-medium",Typeface.NORMAL)
    val versionLabel=TextView(context).apply {
        setTextSize(14f);setTextColor(Signal.fg);typeface=medium;includeFontPadding=false
        maxLines=2;ellipsize=TextUtils.TruncateAt.END
    }
    val action=Button(context).apply {
        setText(R.string.update_now);isAllCaps=false;setTextSize(14f);typeface=medium;includeFontPadding=false
        minWidth=dp(48);minimumWidth=dp(48);minHeight=dp(48);minimumHeight=dp(48)
        stateListAnimator=null
        setTextColor(ColorStateList(arrayOf(intArrayOf(-android.R.attr.state_enabled),intArrayOf()),intArrayOf(Signal.muted,Signal.soft)))
        val button=surface(Color.rgb(42,32,59),12)
        background=InsetDrawable(RippleDrawable(ColorStateList.valueOf(0x446A57AF),button,null),0,dp(8),0,dp(8))
        setPaddingRelative(dp(11),dp(8),dp(11),dp(8))
    }
    private var shownVersion:String?=null

    init {
        orientation=HORIZONTAL;gravity=Gravity.CENTER_VERTICAL;visibility=View.GONE
        setPaddingRelative(dp(13),0,dp(6),0);elevation=dp(4).toFloat()
        background=surface(Color.rgb(20,21,32),16,Color.rgb(61,62,81))
        if(!tight){
            val icon=ImageView(context).apply {
                setImageResource(R.drawable.ic_update_download)
                setPadding(dp(5),dp(5),dp(5),dp(5))
                background=surface(Color.rgb(30,34,51),10)
                importantForAccessibility=View.IMPORTANT_FOR_ACCESSIBILITY_NO
            }
            addView(icon,LayoutParams(dp(28),dp(28)))
        }
        addView(versionLabel,LayoutParams(0,-2,1f).apply{marginStart=if(tight)0 else dp(9);marginEnd=dp(4)})
        addView(action,LayoutParams(-2,-2))
    }

    override fun onMeasure(widthMeasureSpec:Int,heightMeasureSpec:Int){
        val width=minOf(MeasureSpec.getSize(widthMeasureSpec),dp(480))
        super.onMeasure(MeasureSpec.makeMeasureSpec(width,MeasureSpec.EXACTLY),heightMeasureSpec)
    }

    fun bind(version:String?,enabled:Boolean){
        action.isEnabled=enabled
        if(version==shownVersion)return
        shownVersion=version
        if(version==null){visibility=View.GONE;return}
        val full=resources.getString(R.string.new_version,version)
        // The narrow/large-font variant spends its width on the version, not a decorative icon.
        versionLabel.text=if(tight)version else full
        versionLabel.contentDescription=full
        action.contentDescription=resources.getString(R.string.install_version,version)
        action.tooltipText=action.contentDescription
        visibility=View.VISIBLE
    }
}
