package ru.pocketpc.remote

import android.annotation.SuppressLint
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Bitmap
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView

@SuppressLint("ViewConstructor")
internal class NowPlayingCard(context:Context):LinearLayout(context) {
    private fun d(n:Int)=(n*resources.displayMetrics.density+.5f).toInt()
    private fun panel(fill:Int,radius:Int,border:Boolean=false)=GradientDrawable().apply{
        setColor(fill);cornerRadius=d(radius).toFloat();if(border)setStroke(d(1),Signal.border)
    }
    private fun label(size:Int,color:Int)=TextView(context).apply{
        textSize=size.toFloat();setTextColor(color);includeFontPadding=false
        maxLines=1;ellipsize=TextUtils.TruncateAt.END;setTextIsSelectable(false)
    }
    private val art=ImageView(context).apply{
        background=panel(0xff191422.toInt(),9);clipToOutline=true;importantForAccessibility=View.IMPORTANT_FOR_ACCESSIBILITY_NO
    }
    private val title=label(17,Signal.fg).apply{typeface=Typeface.create("sans-serif-medium",Typeface.NORMAL)}
    private val artist=label(14,Signal.muted)
    private val state=label(12,Signal.soft)
    private var current:NowPlaying?=null
    init{
        orientation=HORIZONTAL;gravity=Gravity.CENTER_VERTICAL;visibility=GONE
        setPadding(d(12),d(9),d(12),d(9));background=panel(Signal.tile,14,true)
        addView(art,LayoutParams(d(64),d(64)));val words=LinearLayout(context).apply{orientation=VERTICAL}
        addView(words,LayoutParams(0,-2,1f).apply{marginStart=d(13)})
        words.addView(title);words.addView(artist,LayoutParams(-1,-2).apply{topMargin=d(3)})
        words.addView(state,LayoutParams(-1,-2).apply{topMargin=d(5)});state.compoundDrawablePadding=d(5)
        cover(null)
    }
    fun bind(track:NowPlaying?){
        if(track==current)return
        if(track?.artworkId!=current?.artworkId || track==null)cover(null)
        current=track;visibility=if(track==null)GONE else VISIBLE
        if(track==null){title.text="";artist.text="";state.text="";return}
        title.text=track.title.ifEmpty{track.artist};artist.text=track.artist
        artist.visibility=if(track.artist.isNotEmpty() && track.title.isNotEmpty())VISIBLE else GONE
        val (text,icon)=when(track.state){
            "playing"->R.string.music_playing to R.drawable.ic_music_levels
            "paused"->R.string.music_paused to R.drawable.ic_music_pause
            "stopped"->R.string.music_stopped to R.drawable.ic_music_stop
            else->R.string.music_unknown to R.drawable.ic_music_note
        }
        state.setText(text);state.setCompoundDrawablesRelative(context.getDrawable(icon)?.mutate()?.apply{
            setTint(Signal.soft);setBounds(0,0,d(15),d(15))
        },null,null,null)
    }
    fun cover(bitmap:Bitmap?){
        if(bitmap==null || current==null){
            art.scaleType=ImageView.ScaleType.CENTER;art.imageTintList=ColorStateList.valueOf(Signal.soft)
            art.setImageResource(R.drawable.ic_music_note)
        }else{
            art.scaleType=ImageView.ScaleType.CENTER_CROP;art.imageTintList=null;art.setImageBitmap(bitmap)
        }
    }
}
