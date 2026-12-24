package ru.pocketpc.remote

import android.app.Activity
import android.app.Dialog
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.ColorDrawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.os.Build
import android.os.SystemClock
import android.text.InputFilter
import android.text.InputType
import android.text.Editable
import android.text.TextWatcher
import android.view.Gravity
import android.view.View
import android.view.WindowInsets
import android.view.WindowManager
import android.widget.*
import org.json.JSONObject

/** Pure presentation: no network client or OS commands here. All taps return to the Activity's guarded paths. */
// Programmatic, callback-bound child of MainActivity; there is no XML inflation path.
@android.annotation.SuppressLint("ViewConstructor")
internal class DashboardControls(
    private val a:Activity, lock:Button, shutdown:Button,
    private val mediaTap:(String)->Unit, private val powerTap:(String,Int?)->Unit,
    private val cancelTap:()->Unit, private val quickTap:(QuickApp?)->Unit
):LinearLayout(a) {
    private val trackCard=NowPlayingCard(a)
    private var centerState:String?=null
    private val mediaRow=row()
    private val mediaButtons=mutableListOf<ImageButton>()
    private val powerHeading=col()
    private val sleep=action("Сон",R.drawable.ic_control_sleep){powerTap("sleep",null)}
    private val restart=action("Перезагрузить",R.drawable.ic_control_restart){powerTap("restart",null)}
    private val firstGap=View(a);private val secondGap=View(a)
    private val timerGroup=col()
    private val timerButton=action("Таймер",R.drawable.ic_control_timer){showSheet()}
    private val timerRow=row()
    private val displayGap=View(a)
    private val activeTimerGap=View(a)
    private val displayButton=action(a.getString(R.string.display_off),R.drawable.ic_quick_display){quickTap(null)}
    private val quickSection=QuickLaunchSection(a){app->quickTap(app)}
    private val expireQuick=Runnable{bindQuick(null,false)}
    private val countdownBox=row()
    private val caption=label("",13,Signal.muted)
    private val remaining=label("",22,Signal.soft,true)
    private val cancel=action("Отменить"){cancelTap()}
    private var latest:JSONObject?=null
    private var usable=false
    private var reading:TimerReading?=null
    private var sampleMs=0L
    private var sheet:Dialog?=null
    private val tick=object:Runnable {
        override fun run(){
            val t=reading?:return
            val elapsed=((SystemClock.elapsedRealtime()-sampleMs).coerceAtLeast(0)/1000).coerceAtMost(86400).toInt()
            val seconds=(t.seconds-elapsed).coerceAtLeast(0)
            remaining.text=if(seconds>0)ControlStatus.clock(seconds) else "Проверяем…"
            // Presentation clock only. The next normal poll confirms expiry, never a phone-side action.
            if(seconds>0 && isShown && a.hasWindowFocus())postDelayed(this,1000L)
        }
    }
    private fun d(n:Int)=(n*resources.displayMetrics.density+.5f).toInt()
    private fun row()=LinearLayout(a).apply{orientation=HORIZONTAL;gravity=Gravity.CENTER_VERTICAL}
    private fun col()=LinearLayout(a).apply{orientation=VERTICAL}
    private fun label(s:String,size:Int,color:Int,bold:Boolean=false)=TextView(a).apply{
        text=s;textSize=size.toFloat();setTextColor(color);includeFontPadding=false
        if(bold)typeface=Typeface.create("sans-serif-medium",Typeface.NORMAL)
    }
    private fun shape(fill:Int,r:Int=14)=GradientDrawable().apply{setColor(fill);cornerRadius=d(r).toFloat();setStroke(d(1),Signal.border)}
    private fun surface(strong:Boolean)=RippleDrawable(ColorStateList.valueOf(0x446a57af),
        if(strong)Signal.surface(a,14f,Color.rgb(32,23,52),true) else shape(Signal.tile),null)
    private fun tint(b:Button,selected:Boolean) {
        b.isSelected=selected;b.background=surface(selected)
        b.compoundDrawableTintList=ColorStateList.valueOf(if(selected)Signal.soft else Signal.fg)
        b.setTextColor(ColorStateList(arrayOf(intArrayOf(-android.R.attr.state_enabled),intArrayOf()),intArrayOf(Signal.muted,if(selected)Signal.soft else Signal.fg)))
    }
    private fun action(s:String,icon:Int=0,fn:()->Unit)=Button(a).apply{
        text=s;isAllCaps=false;minWidth=0;minimumWidth=0;minHeight=d(48);minimumHeight=d(48)
        setPadding(d(8),d(6),d(8),d(6));textSize=14f;tint(this,false)
        if(icon!=0){val g=a.getDrawable(icon)?.mutate();g?.setTint(Signal.fg);g?.setBounds(0,0,d(18),d(18));setCompoundDrawablesRelative(g,null,null,null);compoundDrawablePadding=d(4)}
        setOnClickListener{fn()}
    }
    private fun addWeighted(p:LinearLayout,v:View){p.addView(v,LayoutParams(0,-2,1f))}
    private fun spacer(p:LinearLayout,h:Int){p.addView(View(a),LayoutParams(1,d(h)))}
    private fun gap(p:LinearLayout,w:Int){p.addView(View(a),LayoutParams(d(w),1))}
    private fun show(v:View,flag:Boolean){v.visibility=if(flag)View.VISIBLE else View.GONE}
    init{
        orientation=VERTICAL
        mediaRow.setPadding(0,d(7),0,d(4))
        for((i,entry) in listOf(Triple("previous","Предыдущий трек",R.drawable.ic_control_previous),Triple("play_pause","Воспроизведение или пауза",R.drawable.ic_control_play_pause),Triple("next","Следующий трек",R.drawable.ic_control_next)).withIndex()){
            if(i>0)gap(mediaRow,8)
            val b=ImageButton(a).apply{
                contentDescription=entry.second;setImageResource(entry.third);imageTintList=ColorStateList.valueOf(if(i==1)Signal.soft else Signal.fg)
                scaleType=ImageView.ScaleType.CENTER;background=surface(i==1);minimumHeight=d(48)
                setOnClickListener { if(usable && ControlStatus.supports(latest,"media"))mediaTap(entry.first) }
            }
            mediaButtons+=b;mediaRow.addView(b,LayoutParams(0,d(48),1f))
        }
        addView(trackCard,LayoutParams(-1,-2));addView(mediaRow)
        spacer(powerHeading,10);powerHeading.addView(View(a).apply{setBackgroundColor(Signal.border)},LayoutParams(-1,d(1)))
        spacer(powerHeading,12);powerHeading.addView(label("Питание",17,Signal.fg,true));addView(powerHeading)
        spacer(this,8)
        val top=row();addWeighted(top,lock);top.addView(firstGap,LayoutParams(d(8),1));addWeighted(top,sleep);addView(top)
        spacer(this,8)
        val bottom=row();addWeighted(bottom,restart);bottom.addView(secondGap,LayoutParams(d(8),1));addWeighted(bottom,shutdown);addView(bottom)
        spacer(timerGroup,8);addWeighted(timerRow,timerButton);timerRow.addView(displayGap,LayoutParams(d(8),1));addWeighted(timerRow,displayButton)
        countdownBox.apply{background=shape(Color.rgb(24,18,35));setPadding(d(11),d(8),d(8),d(8))}
        countdownBox.addView(ImageView(a).apply{setImageResource(R.drawable.ic_control_timer);imageTintList=ColorStateList.valueOf(Signal.soft);importantForAccessibility=View.IMPORTANT_FOR_ACCESSIBILITY_NO},LayoutParams(d(21),d(21)))
        gap(countdownBox,10);val words=col().apply{addView(caption);addView(remaining)};addWeighted(countdownBox,words)
        gap(countdownBox,6);countdownBox.addView(cancel);timerGroup.addView(countdownBox);timerGroup.addView(activeTimerGap,LayoutParams(1,d(8)));timerGroup.addView(timerRow);addView(timerGroup);addView(quickSection)
    }
    fun showCover(bitmap:android.graphics.Bitmap?){trackCard.cover(bitmap)}
    fun render(status:JSONObject?,sampledAt:Long,enabled:Boolean,track:NowPlaying?=NowPlaying.from(status)) {
        trackCard.bind(track)
        if(centerState!=track?.state){
            centerState=track?.state
            val (icon,desc)=when(centerState){
                "playing"->R.drawable.ic_music_pause to R.string.music_pause_action
                "paused","stopped"->R.drawable.ic_music_play to R.string.music_play_action
                else->R.drawable.ic_control_play_pause to R.string.music_toggle_action
            }
            mediaButtons[1].setImageResource(icon);mediaButtons[1].contentDescription=a.getString(desc)
        }
        latest=status;usable=enabled
        val media=ControlStatus.supports(status,"media");val canSleep=ControlStatus.supports(status,"sleep");val canRestart=ControlStatus.supports(status,"restart")
        show(mediaRow,media);show(powerHeading,canSleep||canRestart||media);show(sleep,canSleep);show(firstGap,canSleep);show(restart,canRestart);show(secondGap,canRestart)
        for(b in mediaButtons){b.isEnabled=enabled && media;b.alpha=if(b.isEnabled)1f else .55f}
        sleep.isEnabled=canSleep && enabled;restart.isEnabled=canRestart && enabled
        val supported=ControlStatus.supports(status,"power_timer")
        val t=if(supported)ControlStatus.timer(status)else null
        val empty=supported && status!=null && status.has("power_timer") && status.isNull("power_timer")
        show(timerButton,empty);show(countdownBox,t!=null)
        timerButton.isEnabled=enabled&&empty;cancel.isEnabled=enabled && t!=null
        if(!enabled || !empty)sheet?.dismiss()
        removeCallbacks(tick);reading=t;sampleMs=sampledAt
        removeCallbacks(expireQuick)
        val now=SystemClock.elapsedRealtime()
        val fresh=status!=null && QuickApps.fresh(sampledAt,now)
        val hasQuick=bindQuick(if(fresh)status else null,enabled)
        if(hasQuick)postDelayed(expireQuick,QuickApps.MAX_AGE_MS-(now-sampledAt))
        if(t!=null){caption.text=a.getString(R.string.timer_due,ControlStatus.scheduled(t.action));tick.run()}
    }
    private fun bindQuick(status:JSONObject?,enabled:Boolean):Boolean {
        val display=ControlStatus.supports(status,"display_off")
        val apps=QuickApps.from(status)
        val timer=timerButton.visibility==VISIBLE
        val counting=countdownBox.visibility==VISIBLE
        show(displayButton,display);displayButton.isEnabled=enabled && display
        show(displayGap,display && timer);show(activeTimerGap,counting && display)
        show(timerRow,timer || display);show(timerGroup,timer || counting || display)
        quickSection.bind(apps,enabled)
        return display || apps.isNotEmpty()
    }
    fun pause(){removeCallbacks(tick);removeCallbacks(expireQuick);bindQuick(null,false);sheet?.dismiss();sheet=null}
    override fun onDetachedFromWindow(){pause();super.onDetachedFromWindow()}
    override fun onWindowFocusChanged(hasWindowFocus:Boolean){
        super.onWindowFocusChanged(hasWindowFocus);removeCallbacks(tick);if(hasWindowFocus && reading!=null)tick.run()
    }

    private fun showSheet(){
        if(!usable || sheet!=null || !timerButton.isEnabled)return
        val dlg=Dialog(a).apply{requestWindowFeature(android.view.Window.FEATURE_NO_TITLE)}
        val panel=col().apply{background=shape(Color.rgb(18,20,30),20);setPadding(d(18),d(12),d(18),d(16))}
        val scroll=ScrollView(a).apply{isFillViewport=false;addView(panel)}
        val holder=col().apply{setPadding(d(10),d(10),d(10),d(8));addView(scroll)}
        panel.addView(View(a).apply{background=shape(Signal.border,3)},LayoutParams(d(48),d(4)).apply{gravity=Gravity.CENTER_HORIZONTAL})
        spacer(panel,14);panel.addView(label("Таймер питания",22,Signal.fg,true));spacer(panel,6)
        panel.addView(label("ПК выполнит действие через выбранное время.",14,Signal.muted))
        spacer(panel,17);panel.addView(label("Действие",14,Signal.muted,true));spacer(panel,6)
        val available=listOf("shutdown","sleep","restart").filter{it=="shutdown"||ControlStatus.supports(latest,it)}
        var selected="shutdown";var preset:Int?=30
        val actionButtons=mutableMapOf<String,Button>();val times=mutableMapOf<Int?,Button>()
        val custom=EditText(a).apply{
            isSingleLine=true;isSaveEnabled=false;inputType=InputType.TYPE_CLASS_NUMBER
            hint="От 1 до 1440 минут";contentDescription="Своё время в минутах";filters=arrayOf(InputFilter.LengthFilter(4))
            setTextColor(Signal.fg);setHintTextColor(Signal.muted);setPadding(d(12),d(8),d(12),d(8));minHeight=d(48)
        }
        val summary=label("",15,Signal.fg,true)
        fun minutes()=preset?:custom.text.toString().toIntOrNull()?.takeIf{it in 1..1440}
        val launch=action("Запустить"){
            val n=minutes()
            if(n!=null && usable && timerButton.isEnabled && (selected=="shutdown"||ControlStatus.supports(latest,selected))){
                dlg.dismiss();powerTap(selected,n*60)
            }
        }
        tint(launch,true)
        fun refresh(){
            actionButtons.forEach{(key,b)->tint(b,key==selected)};times.forEach{(key,b)->tint(b,key==preset)}
            show(custom,preset==null);val n=minutes();launch.isEnabled=n!=null
            summary.text=if(n==null)"Укажи от 1 до 1440 минут" else a.getString(R.string.timer_summary,ControlStatus.scheduled(selected),n)
        }
        // Wrap choices rather than truncating action names on small screens / large fonts.
        val compact=resources.configuration.screenWidthDp<350 || resources.configuration.fontScale>1.3f
        fun <T> choices(items:List<T>,columns:Int,make:(T)->Button){
            for(group in items.chunked(columns)){val r=row();for((i,item) in group.withIndex()){if(i>0)gap(r,5);addWeighted(r,make(item))};panel.addView(r);spacer(panel,5)}
        }
        choices(available,if(compact)1 else 3){act->
            action(if(act=="restart")"Перезагрузка" else ControlStatus.name(act)){selected=act;refresh()}.also{b->
                val icon=when(act){"sleep"->R.drawable.ic_control_sleep;"restart"->R.drawable.ic_control_restart;else->R.drawable.ic_control_shutdown}
                val drawable=a.getDrawable(icon)?.mutate()?.apply{setBounds(0,0,d(20),d(20))}
                if(compact)b.setCompoundDrawablesRelative(drawable,null,null,null)
                else {b.setCompoundDrawablesRelative(null,drawable,null,null);b.minHeight=d(62);b.setPadding(d(3),d(8),d(3),d(8))}
                b.compoundDrawablePadding=d(4);actionButtons[act]=b
            }
        }
        spacer(panel,6);panel.addView(label("Через",14,Signal.muted,true));spacer(panel,6)
        choices(listOf(15,30,60,null),if(compact)2 else 4){n->
            action(when(n){15->"15 мин";30->"30 мин";60->"1 час";else->"Свой"}){preset=n;refresh();if(n==null)custom.requestFocus()}.also{times[n]=it}
        }
        panel.addView(custom);custom.addTextChangedListener(object:TextWatcher{
            override fun beforeTextChanged(s:CharSequence?,start:Int,count:Int,after:Int){}
            override fun onTextChanged(s:CharSequence?,start:Int,before:Int,count:Int){refresh()}
            override fun afterTextChanged(s:Editable?){}
        })
        spacer(panel,8);val summaryBox=col().apply{background=shape(Signal.tile);setPadding(d(12),d(10),d(12),d(10));addView(label("Запланировано",12,Signal.muted));spacer(this,3);addView(summary)};panel.addView(summaryBox)
        spacer(panel,8);panel.addView(label("Таймер можно отменить до выполнения.",13,Signal.muted));spacer(panel,10)
        val buttons=row();addWeighted(buttons,action("Отмена"){dlg.dismiss()});gap(buttons,8);addWeighted(buttons,launch);panel.addView(buttons)
        refresh();dlg.setContentView(holder);dlg.setTitle("Таймер питания")
        dlg.window?.apply{setBackgroundDrawable(ColorDrawable(Color.TRANSPARENT));setGravity(Gravity.BOTTOM);setLayout(-1,-2)
            if(Build.VERSION.SDK_INT<30){@Suppress("DEPRECATION") setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)}
            else setDecorFitsSystemWindows(false)}
        holder.setOnApplyWindowInsetsListener{v,ins->
            if(Build.VERSION.SDK_INT>=30){val safe=ins.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime());v.setPadding(d(10)+safe.left,d(10),d(10)+safe.right,d(8)+safe.bottom)}
            ins
        }
        dlg.setOnDismissListener{if(sheet===dlg)sheet=null};sheet=dlg;dlg.show()
    }
}
