package ru.pocketpc.remote

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.view.WindowInsets
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.widget.*
import org.json.JSONObject
import java.util.Locale
import java.util.concurrent.Executors
import javax.net.ssl.SSLException

class MainActivity:Activity() {
    private val bg=Signal.bg; private val panel=Signal.tile; private val accent=Signal.soft; private val fg=Signal.fg
    private val muted=Signal.muted; private val warn=Signal.red; private val line=Signal.border
    private lateinit var face:SignalFace;private lateinit var emotion:TextView;private lateinit var dot:TextView
    private lateinit var updateNotice:UpdateNotice
    private lateinit var screenScroll:ScrollView
    private lateinit var extra:LinearLayout;private val meters=HashMap<String,SignalMeter>()
    private val updateWorker=Executors.newSingleThreadExecutor()
    // Main-thread ownership of one explicit handoff; old Activity callbacks cannot release a newer tap.
    private var installAttempt:Any?=null
    private var installPermissionDialog:AlertDialog?=null
    private fun finishInstallAttempt(attempt:Any?){
        if(installAttempt!==attempt)return
        installAttempt=null
        if(::updateNotice.isInitialized)updateNotice.action.isEnabled=true
    }
    private var observedPrefs:android.content.SharedPreferences?=null
    private val offerListener=android.content.SharedPreferences.OnSharedPreferenceChangeListener{_,key->
        if(active && !isDestroyed && (key==null || key=="pending"))refreshOffers()
    }
    // Tests substitute only channel availability and the system installer boundary, never network trust.
    internal var publicOffersEnabled:()->Boolean={GlobalRelease.configured(this)}
    internal var prepareInstaller:(UpdateInfo)->Intent?={info->if(packageManager.canRequestPackageInstalls())AppUpdate.installer(this,info) else null}
    private fun refreshOffers(){
        val pin=currentPair?.pin
        updateWorker.execute{
            val state=OfferStore.read(applicationContext,pin,publicOffersEnabled())
            runOnUiThread{if(!isDestroyed && active && currentPair?.pin==pin && state.unchanged())displayOffers(state)}
        }
    }
    private fun displayOffers(state:OfferStore.Snapshot){
        offers.set(AppUpdate.Source.PUBLIC,state.pub);offers.set(AppUpdate.Source.LAN,state.lan);renderUpdate()
    }
    private var globalRunning=false;private var globalAgainAt=0L;private var updateRunning=false;private var checkedPin:String?=null;private var checkAgainAt=0L;private val offers=UpdateOffers();private val pendingInfo get()=offers.best
    private var pollRunning=false;private var pollPending=false;private var forgetting=false;private var savingWake:Pairing?=null
    @Volatile private var pairGeneration=0
    private val reconnectWorker=Executors.newSingleThreadExecutor()
    private var reconnectAttempt:ReconnectAttempt?=null
    private var reconnectSave:Any?=null
    private var nextReconnectAt=0L
    private var restoring=false;private var didRestore=false;private companion object { val vaultIO=Executors.newSingleThreadExecutor() }
    private val worker=Executors.newSingleThreadExecutor(); private val handler=Handler(Looper.getMainLooper())
    @Volatile private var epoch=0; @Volatile private var active=false; private var busy=false; private var dragging=false
    private var connected=false; private var snapshot:JSONObject?=null
    private var api:RemoteApi?=null; private var currentPair:Pairing?=null; private lateinit var vault:Vault
    private var wakingUntil=0L; private var nextWake=0L
    // The test replaces persistence with an in-memory sink; production always uses the existing vault.
    internal var persistWake:(String)->Unit = {vault.save(it)}
    // Replaced only in the native UI test so tapping the real button sends no datagram.
    internal var wakeTransport:(android.content.Context,Pairing)->Unit = ::sendWake
    private lateinit var wakeCard:LinearLayout; private lateinit var wakeButton:ImageButton
    private lateinit var wakeHint:TextView; private lateinit var wakeSettings:Button
    private fun now()=android.os.SystemClock.elapsedRealtime()
    private lateinit var page:LinearLayout; private lateinit var title:TextView; private lateinit var badge:TextView
    private lateinit var status:TextView; private lateinit var errorText:TextView; private lateinit var secret:EditText
    private lateinit var connButton:Button; private lateinit var retryTop:Button
    private lateinit var volume:SeekBar; private lateinit var volLabel:TextView; private lateinit var mute:Button
    private lateinit var lock:Button; private lateinit var shutdown:Button
    private val covers=ArtworkLoader { bitmap->if(::controls.isInitialized)controls.showCover(bitmap) }
    private lateinit var networkCard:NetworkCard
    private lateinit var controls:DashboardControls; private var sampledAt=0L
    private val fields=HashMap<String,TextView>()
    private var confirmDialog:AlertDialog?=null; private var scanned:String?=null
    override fun onCreate(saved:Bundle?) {
        super.onCreate(saved); window.statusBarColor=bg; window.navigationBarColor=bg
        vault=Vault(applicationContext);pairing()
        updateWorker.execute{
            val prefs=getSharedPreferences("global_releases_v1",MODE_PRIVATE);prefs.getString("pending",null)
            runOnUiThread{if(!isDestroyed){observedPrefs=prefs;prefs.registerOnSharedPreferenceChangeListener(offerListener);if(active)refreshOffers()}}
            runCatching{GlobalRelease.schedule(applicationContext)}
        }
    }
    private fun restorePair(){
        if(restoring || didRestore || currentPair!=null || busy)return
        restoring=true;val generation=pairGeneration
        vaultIO.execute{
            val restored=runCatching{vault.load()?.let{Pairing.parse(it)}?.let{it to localApi(applicationContext,it)}}.getOrNull()
            runOnUiThread{
                restoring=false
                if(isDestroyed || !active || generation!=pairGeneration || currentPair!=null || busy)return@runOnUiThread
                didRestore=true
                if(restored!=null){currentPair=restored.first;api=restored.second;dashboard();poll()}
            }
        }
    }
    override fun onResume(){
        super.onResume();active=true
        refreshOffers()
        checkPublic(false)
        if(api!=null){offline("Подключаемся к компьютеру…",false);poll()}else{if(::connButton.isInitialized)connButton.isEnabled=true;restorePair()}
    }
    override fun onPause(){active=false;cancelReconnect();covers.clear();epoch++;installPermissionDialog?.dismiss();installPermissionDialog=null;finishInstallAttempt(installAttempt);busy=false;dragging=false;pollPending=false;handler.removeCallbacks(poller);confirmDialog?.dismiss();confirmDialog=null;if(::controls.isInitialized)controls.pause();if(::networkCard.isInitialized)networkCard.pause();super.onPause()}
    override fun onPostResume(){super.onPostResume();scanned?.let{scanned=null;connect(it)}}
    override fun onDestroy(){cancelReconnect();reconnectWorker.shutdownNow();covers.close();observedPrefs?.unregisterOnSharedPreferenceChangeListener(offerListener);worker.shutdownNow();updateWorker.shutdownNow();super.onDestroy()}
    private fun d(n:Int)=(n*resources.displayMetrics.density+0.5f).toInt()
    private fun shape(color:Int,r:Int=16,stroke:Int=0)=GradientDrawable().apply{setColor(color);cornerRadius=d(r).toFloat();if(stroke!=0)setStroke(d(1),stroke)}
    private fun text(s:String,size:Int,c:Int=fg,bold:Boolean=false)=TextView(this).apply{
        text=s;textSize=size.toFloat();setTextColor(c);includeFontPadding=false
        typeface=if(bold)Typeface.create("sans-serif-medium",Typeface.NORMAL) else Typeface.create("sans-serif",Typeface.NORMAL)
    }
    private fun column()=LinearLayout(this).apply{orientation=LinearLayout.VERTICAL}
    private fun row()=LinearLayout(this).apply{orientation=LinearLayout.HORIZONTAL;gravity=Gravity.CENTER_VERTICAL}
    private fun space(p:LinearLayout,n:Int=12){p.addView(View(this),LinearLayout.LayoutParams(1,d(n)))}
    private fun gap(p:LinearLayout,n:Int=10){p.addView(View(this),LinearLayout.LayoutParams(d(n),1))}
    private fun weighted(p:LinearLayout,v:View){p.addView(v,LinearLayout.LayoutParams(0,-2,1f))}
    private fun card(p:LinearLayout=page):LinearLayout=column().apply{background=shape(panel,16,line);setPadding(d(17),d(16),d(17),d(16));p.addView(this,LinearLayout.LayoutParams(-1,-2))}
    private fun button(s:String,strong:Boolean=false,danger:Boolean=false,fn:()->Unit)=Button(this).apply{
        text=s;isAllCaps=false;minWidth=0;minimumWidth=0;setTextSize(15f)
        minHeight=d(48);minimumHeight=d(48);setPadding(d(12),d(8),d(12),d(8))
        val inside=if(strong)Color.rgb(32,23,52) else panel
        background=android.graphics.drawable.RippleDrawable(ColorStateList.valueOf(0x446A57AF),if(strong)Signal.surface(context,14f,inside,true) else shape(inside,14,line),null)
        val ink=if(strong)accent else fg
        setTextColor(ColorStateList(arrayOf(intArrayOf(-android.R.attr.state_enabled),intArrayOf()),intArrayOf(muted,ink)))
        setOnClickListener{fn()}
    }
    private fun addBrandHeader(heading:TextView, gapDp:Int){
        page.addView(eyebrow(getString(R.string.app_name)));space(page,gapDp);page.addView(heading)
    }
    private fun section(s:String){space(page,22);page.addView(text(s,12,muted,true).apply{letterSpacing=.10f});space(page,9)}
    private fun base(){
        val layout=column().apply { setBackgroundColor(bg) }
        layout.setOnApplyWindowInsetsListener {v,i->
            if(Build.VERSION.SDK_INT>=30){
                val safe=i.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
                v.setPadding(safe.left,safe.top,safe.right,safe.bottom)
            }else{
                @Suppress("DEPRECATION")
                v.setPadding(i.systemWindowInsetLeft,i.systemWindowInsetTop,i.systemWindowInsetRight,i.systemWindowInsetBottom)
            }
            i
        }
        screenScroll=ScrollView(this).apply{isFillViewport=true}
        page=column().apply{setPadding(d(20),d(22),d(20),d(30));isFocusableInTouchMode=true}
        screenScroll.addView(page)
        layout.addView(screenScroll,LinearLayout.LayoutParams(-1,0,1f))
        // Sibling rather than an overlay: even a two-line notice never covers the last control.
        updateNotice=UpdateNotice(this).apply{action.setOnClickListener{installReady()}}
        layout.addView(updateNotice,LinearLayout.LayoutParams(-1,-2).apply{
            leftMargin=d(20);rightMargin=d(20);bottomMargin=d(16);gravity=Gravity.CENTER_HORIZONTAL
        })
        renderUpdate()
        setContentView(layout)
    }
    private fun eyebrow(s:String)=text(s,12,accent,true).apply{letterSpacing=.12f}
    private fun pairing(){
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE);base()
        addBrandHeader(text("Пульт для телефона",32,fg,true),12);space(page,7)
        page.addView(text("Компьютер под рукой",19,muted));space(page,26)
        val c=card();c.addView(text("Подключить компьютер",21,fg,true));space(c,9)
        c.addView(text("Подключи телефон к домашнему Wi-Fi и открой приглашение в программе на ПК.",15,muted))
        space(c,18);c.addView(button("Сканировать QR-код",true){scan()})
        section("ИЛИ ВВЕДИ КОД");secret=EditText(this).apply{
            setSingleLine(true);hint="pcr1:…";inputType=InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            importantForAutofill=View.IMPORTANT_FOR_AUTOFILL_NO;isSaveEnabled=false;setTextColor(fg);setHintTextColor(muted);textSize=16f
            background=shape(panel,12,line);setPadding(d(14),d(14),d(14),d(14))
        }
        page.addView(secret);space(page,10);connButton=button("Подключиться"){connect(secret.text.toString())}
        page.addView(connButton);space(page,12);errorText=text("",14,warn);errorText.accessibilityLiveRegion=View.ACCESSIBILITY_LIVE_REGION_POLITE;page.addView(errorText)
        space(page,16)
        page.addView(button("Проверить обновления приложения"){checkPublic(true)})
        space(page,20);page.addView(text("Только локальная сеть. Не пересылай код: он даёт доступ к пульту.",13,muted))
    }
    private fun scan(){if(checkSelfPermission(Manifest.permission.CAMERA)!=PackageManager.PERMISSION_GRANTED)requestPermissions(arrayOf(Manifest.permission.CAMERA),701) else startActivityForResult(Intent(this,QrActivity::class.java),702)}
    override fun onRequestPermissionsResult(code:Int,permissions:Array<String>,grants:IntArray){super.onRequestPermissionsResult(code,permissions,grants); if(code==701){if(grants.firstOrNull()==PackageManager.PERMISSION_GRANTED)startActivityForResult(Intent(this,QrActivity::class.java),702)else errorText.text="Без камеры можно вставить код вручную."}}
    @Deprecated("Platform API for a dependency-free native Activity")
    override fun onActivityResult(req:Int,result:Int,data:Intent?){super.onActivityResult(req,result,data)
        if(req==702 && result==RESULT_OK){val code=data?.getStringExtra("pair")?:return;secret.setText(code);scanned=code;if(active){scanned=null;connect(code)}}
    }
    private fun report(t:Throwable):String=when(t){
        is StaleQuickStatus->"Данные устарели. Дождись связи с ПК и нажми ещё раз."
        is WrongWakeSubnet->"Это не сохранённая сеть ПК. Подключись к своему домашнему Wi-Fi."
        is WifiUnavailable->"Подключись к домашнему Wi-Fi, не гостевому. Если включён VPN, разреши локальную сеть или исключи из VPN только «"+getString(R.string.app_name)+"»."
        is SSLException->"Не удалось подтвердить сертификат ПК. Проверь время и получи новое приглашение на компьютере."
        is HttpFailure->when(t.status){401,403->"Пара не авторизована. Подключи ПК заново.";404->if(t.reason=="unknown_app")"Команду удалили на ПК." else "Команда недоступна на этом ПК.";409->when(t.reason){"app_changed"->"Приложение изменилось. Добавь его заново на ПК.";"timer_active"->"На ПК уже запущен таймер. Сначала отмени его.";"timer_not_active"->"Таймер уже не активен.";else->"Подтверждение истекло. Начни действие заново."};429->"Слишком много запросов. Подожди немного.";503->when(t.reason){
            "action_unconfirmed"->"Результат не подтверждён. Проверь состояние ПК перед повтором."
            "media_unavailable"->"Windows не приняла медиакоманду."
            "timer_unavailable"->"Не удалось запустить таймер на ПК."
            "control_busy"->"ПК завершает предыдущее действие. Новая команда не запускалась."
            "network_changed"->"Адрес ПК изменился. Открой программу на ПК и отсканируй новое приглашение."
            "network_unavailable"->"Домашняя сеть ПК недоступна. Проверь подключение компьютера."
            else->"Программа на ПК временно недоступна. Проверь его состояние."
        };in 300..399->"ПК вернул перенаправление. Запрос остановлен.";else->"Сервер отклонил запрос (код "+t.status+")."}
        is java.io.IOException->"ПК недоступен. Проверь домашний Wi-Fi и программу на ПК. Если включён VPN, разреши локальную сеть или исключи из VPN только «"+getString(R.string.app_name)+"»."
        else->"Не удалось прочитать ответ или сохранить пару. Проверь версию программы на ПК."
    }
    private fun <T> job(work:()->T,done:(T)->Unit,fail:(Throwable)->Unit){
        val e=epoch; worker.execute{if(e!=epoch || !active)return@execute;val r=runCatching(work);handler.post{if(!isDestroyed && e==epoch && active)r.fold(done,fail)}}
    }
    private fun connect(code:String){
        if(busy || reconnectSave!=null)return
        val p=try{Pairing.parse(code)}catch(t:Exception){errorText.text=t.message?:"Неверное приглашение.";return}
        cancelReconnect();pairGeneration++;busy=true;connButton.isEnabled=false;errorText.setTextColor(muted);errorText.text="Проверяем защищённое соединение…"
        // Learn Wake-on-LAN information only from the pinned status, not from QR fields;
        // or, on legacy servers, from a separate explicit entry by the owner after pairing.
        val fresh=p.withWake(null,null)
        job({val remote=localApi(applicationContext,fresh);remote to remote.status()},{(remote,s)->
            val generation=pairGeneration
            vaultIO.execute{val saved=runCatching{vault.save(fresh.invitation())}
                runOnUiThread{if(!isDestroyed && generation==pairGeneration){
                    busy=false;connButton.isEnabled=true
                    saved.onSuccess{didRestore=true;currentPair=fresh;wakingUntil=0L;nextWake=0L;secret.text.clear();api=remote;dashboard();if(active){update(s);schedule()}}
                        .onFailure{errorText.setTextColor(warn);errorText.text=report(it)}
                }}
            }
        },{t->busy=false;connButton.isEnabled=true;errorText.setTextColor(warn);errorText.text=report(t)})
    }
    private fun dashboard(){
        window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE);base();fields.clear()
        meters.clear();title=text("Домашний ПК",29,fg,true);addBrandHeader(title,5);space(page,14)
        val capsule=row().apply{setPadding(d(12),d(4),d(12),d(4));background=Signal.surface(context,28f,Color.rgb(11,12,22),true)}
        face=SignalFace(this);capsule.addView(face,LinearLayout.LayoutParams(d(64),d(40)));gap(capsule,10)
        val separator=View(this).apply{setBackgroundColor(line)};capsule.addView(separator,LinearLayout.LayoutParams(d(1),d(22)));gap(capsule,10)
        emotion=text("Подключаемся",15,fg,true)
        dot=text("●",11,muted)
        badge=text("Подключение",12,muted);badge.accessibilityLiveRegion=View.ACCESSIBILITY_LIVE_REGION_POLITE
        val cfg=resources.configuration
        // At high text scales the previous three-column row left only a few letters for the
        // emotion. Keep the face and readable labels, without pushing wake out of the viewport.
        if(cfg.screenWidthDp / cfg.fontScale < 280f){
            val words=column();words.addView(emotion,LinearLayout.LayoutParams(-1,-2))
            val connection=row();connection.addView(dot);gap(connection,5);weighted(connection,badge)
            words.addView(connection,LinearLayout.LayoutParams(-1,-2).apply{topMargin=d(3)})
            weighted(capsule,words)
        }else{
            weighted(capsule,emotion);capsule.addView(dot);gap(capsule,5);capsule.addView(badge)
        }
        page.addView(capsule)
        status=text("",13,muted);status.accessibilityLiveRegion=View.ACCESSIBILITY_LIVE_REGION_POLITE;status.setPadding(0,d(9),0,d(4));page.addView(status)
        // One explicit, accessible wake action alongside manual retry, never below a long help card.
        wakeCard=row()
        wakeButton=ImageButton(this).apply{
            setImageResource(R.drawable.ic_wake_power);imageTintList=ColorStateList(
                arrayOf(intArrayOf(-android.R.attr.state_enabled),intArrayOf()),intArrayOf(muted,accent))
            background=android.graphics.drawable.RippleDrawable(ColorStateList.valueOf(0x446A57AF),
                Signal.surface(context,14f,Color.rgb(32,23,52),true),null)
            scaleType=ImageView.ScaleType.CENTER
            setPadding(d(8),d(8),d(8),d(8));minimumWidth=d(48);minimumHeight=d(48)
            setOnClickListener{if(currentPair?.wakeMac==null)configureWake() else wake()}
        }
        wakeCard.addView(wakeButton,LinearLayout.LayoutParams(d(48),d(48)))
        retryTop=button("Повторить подключение"){handler.removeCallbacks(poller);poll()}
        wakeCard.addView(retryTop,LinearLayout.LayoutParams(0,-2,1f).apply{marginStart=d(8)})
        retryTop.visibility=View.GONE
        page.addView(wakeCard,LinearLayout.LayoutParams(-1,-2))
        wakeHint=text("",12,muted)
        page.addView(wakeHint,LinearLayout.LayoutParams(-1,-2).apply{topMargin=d(10)})
        space(page,18);metricRow("ЦП","cpu","ГП","gpu")
        space(page,9);metricRow("ОЗУ","ram","VRAM","vram")
        networkCard=NetworkCard(this);page.addView(networkCard,LinearLayout.LayoutParams(-1,-2).apply{topMargin=d(9)})
        space(page,20);page.addView(View(this).apply{setBackgroundColor(line)},LinearLayout.LayoutParams(-1,d(1)));space(page,16)
        val sound=column();page.addView(sound);val vr=row();weighted(vr,text("Громкость",17,fg,true));volLabel=text("—",17,accent,true);vr.addView(volLabel);sound.addView(vr)
        volume=SeekBar(this).apply{max=100;contentDescription="Громкость ПК";progressTintList=ColorStateList.valueOf(Signal.purple);progressBackgroundTintList=ColorStateList.valueOf(line);thumbTintList=ColorStateList.valueOf(accent)
            setOnSeekBarChangeListener(object:SeekBar.OnSeekBarChangeListener{
                override fun onProgressChanged(sb:SeekBar?,v:Int,user:Boolean){if(user)volLabel.text=getString(R.string.volume_percent,v)}
                override fun onStartTrackingTouch(sb:SeekBar?){dragging=true}
                override fun onStopTrackingTouch(sb:SeekBar?){dragging=false;val v=progress;command({it.volume(v)},"Громкость изменена")}
            })}
        sound.addView(volume,LinearLayout.LayoutParams(-1,d(42)))
        space(page,12);lock=button("Заблокировать",true){prepare("lock")};shutdown=button("Выключить",danger=true){prepare("shutdown")}
        for((b,id) in listOf(lock to android.R.drawable.ic_lock_lock,shutdown to android.R.drawable.ic_lock_power_off)){
            val glyph=getDrawable(id)?.mutate();glyph?.setTint(if(b===lock)accent else fg);glyph?.setBounds(0,0,d(18),d(18))
            b.setCompoundDrawablesRelative(glyph,null,null,null);b.compoundDrawablePadding=d(6)
        }
        controls=DashboardControls(this,lock,shutdown,
            {key->command({it.media(key)},"Медиакоманда отправлена")},
            {action,delay->prepare(action,delay)},
            {command({it.cancelTimer()},"Таймер отменён")},::quickCommand)
        page.addView(controls)
        space(page,15);extra=column()
        val more=button("Дополнительно  ▾"){}
        more.setOnClickListener{val open=extra.visibility!=View.VISIBLE;extra.visibility=if(open)View.VISIBLE else View.GONE;more.text=if(open)"Свернуть  ▴" else "Дополнительно  ▾"}
        page.addView(more);page.addView(extra);extra.visibility=View.GONE;space(extra,10)
        mute=button("Выключить звук"){val now=snapshot?.opt("muted") as? Boolean;if(now!=null)command({it.mute(!now)},if(now)"Звук включён" else "Звук выключен")};extra.addView(mute)
        space(extra,8)
        wakeSettings=button("Указать MAC-адрес для включения"){configureWake()}
        extra.addView(wakeSettings,LinearLayout.LayoutParams(-1,-2).apply{bottomMargin=d(8)})
        extra.addView(button("Проверить обновления приложения"){if(GlobalRelease.configured(this))checkPublic(true) else checkUpdate(true)});space(extra,8)
        extra.addView(button("Забыть ПК"){AlertDialog.Builder(this).setTitle("Забыть этот ПК?").setMessage("Для подключения понадобится код с компьютера.").setNegativeButton("Отмена",null).setPositiveButton("Забыть"){_,_-> forgetPair()}.show()})
        space(extra,12);extra.addView(text(getString(R.string.app_name)+" · "+BuildConfig.VERSION_NAME,13,muted))
        offline("Ждём ответ от ПК…",false)
    }
    private fun forgetPair(){
        if(forgetting)return
        forgetting=true;cancelReconnect();busy=true;enable();covers.clear();epoch++;pairGeneration++;pollPending=false;handler.removeCallbacks(poller)
        vaultIO.execute{val result=runCatching{vault.clear()};runOnUiThread{
            if(isDestroyed)return@runOnUiThread
            forgetting=false;busy=false
            result.onSuccess{api=null;currentPair=null;savingWake=null;checkedPin=null;acceptReady(AppUpdate.Source.LAN,null);didRestore=true;wakingUntil=0L;nextWake=0L;snapshot=null;connected=false;pairing()}
                .onFailure{enable();showStatus("Не удалось удалить сохранённое сопряжение.");schedule()}
        }}
    }
    private fun metricRow(a:String,ka:String,b:String,kb:String){
        val r=row()
        fun tile(label:String,k:String)=column().apply{background=shape(panel,16,line);setPadding(d(14),d(12),d(14),d(13))
            addView(text(label,14,muted,true));space(this,8);val v=text("—",if(k=="cpu"||k=="gpu")32 else 24,fg,true);fields[k]=v;addView(v)
            val detail=text("Нет данных",if(k=="cpu"||k=="gpu")18 else 14,if(k=="cpu"||k=="gpu")accent else muted,true);fields[k+"Hint"]=detail;addView(detail)
            if(k=="ram"||k=="vram"){space(this,10);val m=SignalMeter(this@MainActivity);meters[k]=m;addView(m,LinearLayout.LayoutParams(-1,d(4)))}
        }
        weighted(r,tile(a,ka));gap(r,8);weighted(r,tile(b,kb));page.addView(r)
    }
    private fun n(j:JSONObject,k:String)= (j.opt(k) as? Number)?.toDouble()?.takeIf{it.isFinite()&&it>=0.0}
    private fun f(v:Double)=String.format(Locale("ru","RU"),"%.1f",v)
    private fun update(j:JSONObject){
        nextReconnectAt=0L;connected=true;snapshot=j;sampledAt=now();wakingUntil=0L;nextWake=0L;learnWake(j);title.text=j.optString("pc_name").takeIf{it.isNotBlank()}?:"Домашний ПК"
        val mood=moodFor(j);face.mood=mood;emotion.text=mood.title;emotion.setTextColor(if(mood==Mood.HOT)warn else fg);dot.setTextColor(Signal.green)
        if(badge.text!="В сети")badge.text="В сети";retryTop.visibility=View.GONE;badge.setTextColor(muted);status.visibility=View.GONE
        fun util(k:String){fields[k]?.text=n(j,k+"_percent")?.let{it.toInt().toString()+"%"}?:"—";fields[k+"Hint"]?.text=n(j,k+"_temp_c")?.let{it.toInt().toString()+" °C"}?:"Нет датчика"}
        fun mem(k:String){val used=n(j,k+"_used_bytes");val total=n(j,k+"_total_bytes");fields[k]?.text=used?.let{f(it/1073741824)}?:"—";fields[k+"Hint"]?.text=total?.let{"из "+f(it/1073741824).removeSuffix(",0")+" ГиБ"}?:"Нет данных";meters[k]?.value=if(used!=null && total!=null && total>0)(used/total).toFloat() else 0f}
        util("cpu");util("gpu");mem("ram");mem("vram")
        val v=n(j,"volume_percent");if(!dragging){volLabel.text=v?.let{getString(R.string.volume_percent,it.toInt())}?:"—";volume.progress=v?.toInt()?:0}
        val m=j.opt("muted") as? Boolean;mute.text=when(m){true->"Включить звук";false->"Выключить звук";null->"Звук недоступен"}
        if(gpuStale(j)){
            for(k in listOf("gpu","vram")){fields[k]?.text="—";fields[k+"Hint"]?.text="Данные устарели"}
            meters["vram"]?.value=0f
        }
        enable();checkUpdate(false);checkPublic(false)
    }
    private fun enable(){
        val blocked=busy||reconnectSave!=null
        val yes=connected&&!blocked;volume.visibility=if(connected && snapshot?.opt("volume_percent") is Number)View.VISIBLE else View.GONE;volume.isEnabled=yes && snapshot?.opt("volume_percent") is Number;mute.isEnabled=yes && snapshot?.opt("muted") is Boolean
        shutdown.isEnabled=yes;lock.isEnabled=yes;retryTop.isEnabled=!blocked
        val visibleStatus=if(connected && active && !forgetting)snapshot else null
        val media=NowPlaying.from(visibleStatus)
        controls.render(visibleStatus,sampledAt,yes && active,media)
        covers.select(api,media?.artworkId,epoch,pairGeneration)
        networkCard.render(visibleStatus,sampledAt)
        val showWake=!connected && currentPair!=null
        wakeButton.visibility=if(showWake)View.VISIBLE else View.GONE
        wakeHint.visibility=wakeButton.visibility
        wakeCard.visibility=if(!connected && (showWake || retryTop.visibility==View.VISIBLE))View.VISIBLE else View.GONE
        val hasMac=currentPair?.wakeMac!=null
        wakeHint.text=when{wakingUntil>now()->"Сигнал отправлен. Ждём, пока загрузятся Windows и программа пульта."
            hasMac->"Отправляй сигнал только в своём домашнем Wi-Fi: у другой сети может быть такая же подсеть."
            else->"Для включения нужен MAC-адрес Ethernet на ПК. Его также можно получить при подключении к обновлённой программе Windows."}
        val wakeLabel=if(!hasMac)"Указать MAC-адрес" else if(wakingUntil>now())"Отправить ещё раз" else "Включить ПК"
        if(wakeButton.contentDescription!=wakeLabel){wakeButton.contentDescription=wakeLabel;wakeButton.tooltipText=wakeLabel}
        wakeButton.isEnabled=showWake&&!blocked&&nextWake<=now()
        wakeSettings.visibility=if(currentPair!=null && (!connected || !hasMac || currentPair?.wakeManual==true))View.VISIBLE else View.GONE
        wakeSettings.text=if(hasMac)"Изменить MAC-адрес для включения" else "Указать MAC-адрес для включения"
        wakeSettings.isEnabled=currentPair!=null&&!blocked
    }
    private fun offline(msg:String,error:Boolean=true){
        connected=false;snapshot=null;face.mood=Mood.OFFLINE;emotion.text=if(error)"ПК недоступен" else "Ищем ПК";emotion.setTextColor(muted);dot.setTextColor(muted);meters.values.forEach{it.value=0f};status.visibility=View.VISIBLE;val label=if(wakingUntil>now())"Ожидаем ПК" else if(error)"Нет связи" else "Подключение";if(badge.text!=label)badge.text=label;retryTop.visibility=if(error)View.VISIBLE else View.GONE;badge.setTextColor(if(wakingUntil>now())accent else if(error)warn else muted);status.text=if(wakingUntil>now())"Проверяем, когда ПК ответит по защищённому соединению…" else msg
        fields.forEach{(k,v)->v.text=if(k.endsWith("Hint"))"Нет данных" else "—"}
        volLabel.text="—";volume.progress=0;mute.text="Звук недоступен";enable()
    }
    private fun acceptReady(source:AppUpdate.Source,candidate:UpdateInfo?){offers.set(source,candidate);renderUpdate()}
    private fun checkPublic(manual:Boolean){checkPublic(manual,false)}
    private fun checkPublic(manual:Boolean,allowMetered:Boolean){
        if(!GlobalRelease.configured(this)){if(manual)Toast.makeText(this,"Публичный канал не настроен. Обновление от сопряжённого ПК доступно в его панели.",Toast.LENGTH_LONG).show();return}
        if(globalRunning || (!manual && now()<globalAgainAt))return
        if(manual && !allowMetered && GlobalRelease.metered(this)){
            AlertDialog.Builder(this).setTitle("Скачать по лимитной сети?").setMessage("Если есть обновление, приложение скачает APK (до 64 МиБ).")
                .setNegativeButton("Отмена",null).setPositiveButton("Проверить и скачать"){_,_->checkPublic(true,true)}.show();return
        }
        globalRunning=true;globalAgainAt=now()+3600000L
        updateWorker.execute{val result=runCatching{GlobalRelease.check(applicationContext,manual,allowMetered)}
            runOnUiThread{
                globalRunning=false;if(isDestroyed)return@runOnUiThread
                result.onSuccess{found->acceptReady(AppUpdate.Source.PUBLIC,found)
                    if(active && (manual||found!=null))Toast.makeText(this,if(found==null)"В публичном канале новой версии нет" else "Доступно обновление "+found.version,Toast.LENGTH_LONG).show()
                }.onFailure{if(it is GlobalRelease.MeteredDownloadDeferred)globalAgainAt=now()+60000L
                    if(active && manual)Toast.makeText(this,if(it is GlobalRelease.MeteredDownloadDeferred)"Скачивание отложено до безлимитной сети." else "Не удалось проверить публичный канал. Проверь интернет или попробуй позже.",Toast.LENGTH_LONG).show()}
            }
        }
    }
    private fun renderUpdate(){
        if(!::updateNotice.isInitialized)return
        val version=pendingInfo?.version
        updateNotice.bind(version,installAttempt==null)
        val clearance=if(version==null)0 else d(8)
        if(screenScroll.paddingBottom!=clearance)screenScroll.setPadding(0,0,0,clearance)
    }
    private fun checkUpdate(manual:Boolean){checkUpdate(manual,false)}
    private fun checkUpdate(manual:Boolean,allowMetered:Boolean){
        val a=api;val pair=currentPair
        if(a==null || pair==null || !connected){if(manual)Toast.makeText(this,"Для проверки нужен подключённый ПК",Toast.LENGTH_SHORT).show();return}
        if(updateRunning){if(manual)Toast.makeText(this,"Проверка уже идёт",Toast.LENGTH_SHORT).show();return}
        if(!manual && checkedPin==pair.pin && now()<checkAgainAt)return
        checkedPin=pair.pin;checkAgainAt=now()+3600000L;updateRunning=true
        updateWorker.execute {
            val result=runCatching{
                val prefs=getSharedPreferences("update_checks",MODE_PRIVATE);val stamp="last_"+pair.pin;val wall=System.currentTimeMillis()
                val saved=prefs.getString("offer_"+pair.pin,null)?.let{runCatching{UpdateInfo.parse(JSONObject(it))}.getOrNull()}
                val current=AppUpdate.currentCode(this)
                val cached=saved?.takeIf{it.code>current && AppUpdate.ready(this,it).isFile}
                if(!manual && (wall-prefs.getLong(stamp,0)) in 0 until 86400000L && (cached!=null || prefs.getLong("pending_"+pair.pin,0)<=current))cached else {
                    val info=try{a.updateInfo()}catch(e:HttpFailure){if(e.status==404)null else throw e}
                    val found=info?.takeIf{it.code>current}?.also{candidate->AppUpdate.acquire(this,candidate,AppUpdate.Source.LAN){dest->a.downloadUpdate(candidate,dest,allowMetered)}}
                    synchronized(OfferStore.gate){prefs.edit().putLong(stamp,wall).putLong("pending_"+pair.pin,found?.code?:0L)
                        .putString("offer_"+pair.pin,found?.json()?.toString()).apply()}
                    found
                }
            }
            runOnUiThread{
                updateRunning=false
                if(isDestroyed || currentPair?.pin!=pair.pin)return@runOnUiThread
                result.onSuccess{found->
                    checkAgainAt=now()+86400000L;acceptReady(AppUpdate.Source.LAN,found)
                    if(active && (manual||found!=null))Toast.makeText(this,if(found==null)"Новой версии на ПК нет" else "Версия "+found.version+" готова к установке",Toast.LENGTH_LONG).show()
                }.onFailure{
                    if(it is GlobalRelease.MeteredDownloadDeferred)checkAgainAt=now()+60000L
                    if(active && manual && !allowMetered && it is GlobalRelease.MeteredDownloadDeferred){
                        AlertDialog.Builder(this).setTitle("Скачать по лимитной сети?").setMessage("Выбранная сеть Wi-Fi лимитная или её тариф неизвестен. APK с ПК может занимать до 64 МиБ.").setNegativeButton("Отмена",null).setPositiveButton("Скачать"){_,_->if(currentPair?.pin==pair.pin)checkUpdate(true,true)}.show()
                    }else if(active && manual)Toast.makeText(this,"Не удалось проверить обновление. Проверь подключение и пакет на ПК.",Toast.LENGTH_LONG).show()
                }
            }
        }
    }
    private fun installReady(){
        if(!active || installAttempt!=null)return
        val chosen=offers.selected?:return;val pin=currentPair?.pin;val e=epoch
        val attempt=Any();installAttempt=attempt;updateNotice.action.isEnabled=false
        updateWorker.execute{
            val result=runCatching{
                val state=OfferStore.read(applicationContext,pin,publicOffersEnabled())
                state to if(state.selected==chosen)prepareInstaller(chosen.second) else null
            }
            runOnUiThread{
                if(installAttempt!==attempt)return@runOnUiThread
                if(isDestroyed || !active || e!=epoch || currentPair?.pin!=pin){finishInstallAttempt(attempt);return@runOnUiThread}
                result.onSuccess{(state,intent)->synchronized(OfferStore.gate){
                    // Prefs were loaded above. If the job withdrew after verification, discard
                    // this tap; the user must explicitly select any remaining LAN alternative.
                    if(!state.unchanged()){finishInstallAttempt(attempt);refreshOffers()}else{
                        displayOffers(state)
                        if(state.selected==chosen)showInstaller(intent,attempt) else finishInstallAttempt(attempt)
                    }
                }}.onFailure{finishInstallAttempt(attempt);refreshOffers();Toast.makeText(this,"Установка недоступна. Проверь обновления ещё раз.",Toast.LENGTH_LONG).show()}
            }
        }
    }
    private fun showInstaller(intent:Intent?,attempt:Any){
        if(intent==null){
            var openingSettings=false
            val dialog=AlertDialog.Builder(this).setTitle("Разрешение Android").setMessage("Чтобы установить проверенное обновление, разрешите PC Buddy устанавливать приложения из этого источника. После возврата снова нажмите «Обновить» внизу экрана.")
                .setNegativeButton("Отмена",null).setPositiveButton("Открыть настройки"){_,_->
                    openingSettings=runCatching{startActivity(Intent(android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,android.net.Uri.parse("package:"+packageName)))}
                        .onFailure{Toast.makeText(this,"Откройте настройки установки приложений вручную.",Toast.LENGTH_LONG).show()}.isSuccess
                }.create()
            dialog.setOnDismissListener{
                if(installPermissionDialog===dialog)installPermissionDialog=null
                if(!openingSettings)finishInstallAttempt(attempt)
            }
            installPermissionDialog=dialog;dialog.show();return
        }
        // An external activity handoff owns the tap until this Activity pauses.
        runCatching{startActivity(intent)}.onFailure{finishInstallAttempt(attempt);Toast.makeText(this,"Установка недоступна. Проверь обновления ещё раз.",Toast.LENGTH_LONG).show()}
    }
    private val poller=Runnable{poll()}
    private fun schedule(){handler.removeCallbacks(poller);if(active&&api!=null)handler.postDelayed(poller,if(connected||wakingUntil>now())4000L else 6500L)}
    private fun poll(){val a=api?:return;if(!active)return
        if(busy||dragging||reconnectAttempt!=null||reconnectSave!=null){schedule();return}
        if(pollRunning){pollPending=true;return}
        val e=epoch;pollRunning=true;pollPending=false
        worker.execute{val r=runCatching{if(e!=epoch || !active)throw InterruptedException();a.status()}
            handler.post{
                pollRunning=false
                if(isDestroyed || !active)return@post
                if(e==epoch && !busy && api===a){
                    r.onSuccess{update(it)}.onFailure{if(it is SSLException||it is HttpFailure||it is WifiUnavailable)wakingUntil=0L;offline(report(it));tryReconnect(a,it)}
                }
                if(pollPending && !busy){pollPending=false;poll()}else schedule()
            }
        }
    }
    private fun cancelReconnect(){
        reconnectAttempt?.cancel();reconnectAttempt=null;nextReconnectAt=0L
    }
    private fun tryReconnect(previousApi:RemoteApi,failure:Throwable){
        val old=currentPair?:return
        // Never retry a command or discover after rejected authentication. This path is
        // called solely by the read-only status poll, only for network/SSL failures.
        if(failure !is java.io.IOException &&
            !(failure is HttpFailure && failure.status==503 && failure.reason in setOf("network_changed","network_unavailable")))return
        if(!active || connected || !old.canReconnect || busy || forgetting || savingWake!=null ||
            reconnectAttempt!=null || reconnectSave!=null || now()<nextReconnectAt)return
        val attempt=ReconnectAttempt();reconnectAttempt=attempt;nextReconnectAt=now()+20000L
        val e=epoch;val g=pairGeneration
        showStatus("Ищем компьютер по защищённому соединению в домашней сети…")
        reconnectWorker.execute{
            val found=runCatching{attempt.find(applicationContext,old)}.getOrNull()
            handler.post discovered@{
                if(reconnectAttempt!==attempt)return@discovered
                reconnectAttempt=null
                if(isDestroyed || !active || e!=epoch || g!=pairGeneration || api!==previousApi ||
                    currentPair!==old || busy || forgetting || savingWake!=null || connected){
                    if(!isDestroyed && active)schedule()
                    return@discovered
                }
                if(found==null){offline(report(failure));schedule();return@discovered}
                // Serialize Vault writes with Wake edits and Forget. An epoch change or
                // network move before the save prevents adopting the stale candidate.
                val ticket=Any();reconnectSave=ticket;busy=true;enable()
                val nextCode=found.pair.invitation()
                fun revert(){
                    // Runs on the same serialized Vault executor. Never overwrite another
                    // pairing or a later Forget; those operations use their own generation.
                    if(pairGeneration==g && vault.load()==nextCode)vault.save(old.invitation())
                }
                fun valid()=active && epoch==e && pairGeneration==g &&
                    runCatching{found.stillOnLan(applicationContext,old)}.getOrDefault(false)
                fun finish(saved:Boolean){
                    reconnectSave=null;busy=false
                    if(saved){
                        currentPair=found.pair;api=localApi(applicationContext,found.pair)
                        if(active){offline("Адрес ПК обновлён. Проверяем подключение…",false);poll()}
                    }else if(active){offline(report(failure));schedule()}
                }
                vaultIO.execute{
                    val saved=runCatching{commitRecovered(::valid,{vault.save(nextCode)},::revert)}.getOrDefault(false)
                    handler.post committed@{
                        if(reconnectSave!==ticket)return@committed
                        if(isDestroyed || g!=pairGeneration || currentPair!==old || api!==previousApi){
                            reconnectSave=null;return@committed
                        }
                        if(saved && !valid()){
                            // Pause/network change may race the completed disk write and UI
                            // callback. Keep controls blocked until conditional rollback ends.
                            vaultIO.execute{
                                val reverted=runCatching{revert()}.isSuccess
                                handler.post reverted@{
                                    if(reconnectSave!==ticket)return@reverted
                                    if(isDestroyed || g!=pairGeneration || currentPair!==old || api!==previousApi){
                                        reconnectSave=null;return@reverted
                                    }
                                    finish(false)
                                    if(!reverted && active)showStatus("Не удалось завершить восстановление адреса. Повтори подключение.")
                                }
                            }
                        }else finish(saved)
                    }
                }
            }
        }
    }
    private fun showStatus(message:String){status.text=message;status.visibility=View.VISIBLE}
    private class StaleQuickStatus:Exception()
    private fun quickCommand(app:QuickApp?){
        val sample=sampledAt
        if(!active || forgetting || !connected || busy || !QuickApps.fresh(sample,now()))return
        if(app==null){if(!ControlStatus.supports(snapshot,"display_off"))return}
        else if(app !in QuickApps.from(snapshot))return
        // Recheck age on the worker too: a previous read may still occupy the queue.
        command({remote->
            if(!QuickApps.fresh(sample,now()))throw StaleQuickStatus()
            if(app==null)remote.displayOff() else remote.launchApp(app.id)
        },if(app==null)getString(R.string.display_accepted) else getString(R.string.quick_accepted,app.name))
    }
    private fun command(fn:(RemoteApi)->JSONObject,msg:String){val a=api?:return;if(!connected||busy)return
        busy=true;handler.removeCallbacks(poller);enable()
        job({fn(a)},{busy=false;enable();Toast.makeText(this,msg,Toast.LENGTH_SHORT).show();poll()},{t->
            busy=false;enable();showStatus(report(t)+(if(t is java.io.IOException)" Результат не подтверждён: перед повтором проверь состояние ПК." else ""));schedule()
        })
    }
    private fun storeWake(next:Pairing,done:((Boolean)->Unit)?=null) {
        val current=currentPair
        if(forgetting || reconnectSave!=null || current==null || current.origin!=next.origin ||
            current.pin!=next.pin || current.spkiSha256!=next.spkiSha256 || current.token!=next.token){
            done?.invoke(false);return
        }
        if(savingWake===next)return
        val g=pairGeneration;savingWake=next
        vaultIO.execute{val ok=runCatching{persistWake(next.invitation())}.isSuccess;runOnUiThread{
            if(isDestroyed || g!=pairGeneration || savingWake!==next)return@runOnUiThread
            savingWake=null
            if(ok)currentPair=next
            if(::wakeButton.isInitialized)enable()
            done?.invoke(ok)
        }}
    }
    private fun suggestedWake(j:JSONObject?):Pair<String,String>?{
        if(j==null)return null
        val mac=Wake.macOrNull(j.optString("wake_mac"))?:return null
        val broadcast=j.optString("wake_broadcast").takeIf{Pairing.isPrivateIPv4(it)}?:return null
        return mac to broadcast
    }
    private fun learnWake(j:JSONObject){
        val p=currentPair?:return
        if(savingWake!=null || forgetting || p.wakeManual || !j.has("wake_mac"))return
        val suggested=suggestedWake(j)
        if(suggested!=null){
            val (mac,b)=suggested
            if(mac!=p.wakeMac||b!=p.wakeBroadcast)storeWake(p.withWake(mac,b))
        }else if(p.wakeMac!=null)storeWake(p.withWake(null,null))
    }
    private fun configureWake(){
        if(reconnectSave!=null)return
        val p=currentPair?:return
        val box=column().apply{setPadding(d(22),d(8),d(22),0)}
        box.addView(text("Введи физический адрес Ethernet именно этого ПК. Его можно найти в Windows: Параметры → Сеть и Интернет → Ethernet.",15,muted));space(box,12)
        val field=EditText(this).apply{hint="AA:BB:CC:DD:EE:FF";setText(p.wakeMac?:"");isSingleLine=true;isSaveEnabled=false;importantForAutofill=View.IMPORTANT_FOR_AUTOFILL_NO;inputType=InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS}
        box.addView(field)
        val builder=AlertDialog.Builder(this).setTitle("MAC-адрес Ethernet").setView(box).setNegativeButton("Отмена",null).setPositiveButton("Сохранить",null)
        val offerAuto=p.wakeManual && suggestedWake(snapshot)!=null
        if(offerAuto)builder.setNeutralButton("Автоматически",null)
        val dlg=builder.create()
        dlg.show()
        val save=dlg.getButton(AlertDialog.BUTTON_POSITIVE);val auto=dlg.getButton(AlertDialog.BUTTON_NEUTRAL)
        fun submit(next:Pairing){
            if(currentPair!==p || forgetting || reconnectSave!=null){dlg.dismiss();return}
            save.isEnabled=false;auto?.isEnabled=false
            storeWake(next){ok->
                if(ok){dlg.dismiss();if(active)Toast.makeText(this,"Адрес сохранён. Сигнал не отправлялся.",Toast.LENGTH_SHORT).show()}
                else {field.error="Не удалось сохранить адрес в защищённом хранилище.";save.isEnabled=true;auto?.isEnabled=true}
            }
        }
        save.setOnClickListener{
            val m=Wake.macOrNull(field.text.toString())
            if(m==null)field.error="Нужен адрес Ethernet из шести пар, например 02:12:34:56:78:9A."
            else submit(p.withWake(m,p.wakeBroadcast,true))
        }
        if(offerAuto)auto?.setOnClickListener{
            val suggested=suggestedWake(snapshot)
            if(suggested==null)field.error="Подключись к ПК для получения автоматического адреса."
            else submit(p.withWake(suggested.first,suggested.second))
        }
    }
    private fun wake(){
        val p=currentPair?:return
        if(connected||busy||reconnectSave!=null||p.wakeMac==null||nextWake>now())return
        busy=true;handler.removeCallbacks(poller);enable()
        // Sending an explicit single datagram is never scheduled by the read-only polling loop.
        job({wakeTransport(this,p)},{busy=false;nextWake=now()+12000;wakingUntil=now()+90000
            offline("Сигнал отправлен",false);Toast.makeText(this,"Сигнал включения отправлен",Toast.LENGTH_SHORT).show();schedule()
        },{t->busy=false;wakingUntil=0L;nextWake=now()+1500
            offline(if(t is WifiUnavailable || t is WrongWakeSubnet)report(t) else "Сигнал не отправлен. Проверь домашний Wi-Fi и разрешение локальной сети в VPN.");schedule()
        })
    }
    private fun prepare(action:String)=prepare(action,null)
    private fun prepare(action:String,delaySeconds:Int?){
        val a=api?:return
        if(!active || !connected || busy || !ControlStatus.actionAllowed(action) || !ControlStatus.validDelay(action,delaySeconds))return
        if(action in setOf("sleep","restart") && !ControlStatus.supports(snapshot,action))return
        if(delaySeconds!=null && (!ControlStatus.supports(snapshot,"power_timer") || snapshot?.has("power_timer")!=true || snapshot?.isNull("power_timer")!=true))return
        busy=true;handler.removeCallbacks(poller);enable()
        job({a.prepare(action,delaySeconds)},{challenge->showConfirm(action,challenge,delaySeconds)}, {busy=false;enable();showStatus(report(it));schedule()})
    }
    private fun showConfirm(action:String,challenge:String)=showConfirm(action,challenge,null)
    private fun showConfirm(action:String,challenge:String,delaySeconds:Int?){
        val scheduled=delaySeconds!=null
        val label=if(scheduled)"Запустить таймер" else if(action=="sleep")"Усыпить" else ControlStatus.name(action)
        val titleText=if(scheduled)"Запустить таймер питания?" else label+" компьютер?"
        val detail=if(delaySeconds!=null)ControlStatus.scheduled(action)+" через "+(delaySeconds/60)+" мин. Таймер продолжит работу, если закрыть приложение на телефоне."
            else when(action){
                "sleep"->"Компьютер перейдёт в спящий режим."
                "restart"->"Windows перезагрузится. Сохрани открытые документы."
                "shutdown"->"Windows завершит работу. Сохрани открытые документы."
                else->"Экран Windows будет заблокирован."
            }
        val dlg=AlertDialog.Builder(this).setTitle(titleText).setMessage(detail+" Подтверждение истечёт через 30 секунд.")
            .setNegativeButton("Отмена",null).setPositiveButton(label,null).create()
        confirmDialog=dlg;var confirmed=false
        dlg.setOnShowListener{
            val ok=dlg.getButton(AlertDialog.BUTTON_POSITIVE);ok.setTextColor(if(action=="shutdown"||action=="restart")warn else accent)
            dlg.getButton(AlertDialog.BUTTON_NEGATIVE).setTextColor(muted)
            ok.setOnClickListener {
                if(confirmed || !active || !connected || confirmDialog!==dlg)return@setOnClickListener
                confirmed=true;ok.isEnabled=false;dlg.dismiss();busy=false
                command({it.confirm(action,challenge,delaySeconds)},if(scheduled)"Таймер запущен" else "Команда отправлена")
            }
        }
        dlg.setOnDismissListener{if(confirmDialog===dlg)confirmDialog=null;if(!confirmed){busy=false;enable();schedule()}}
        dlg.show();handler.postDelayed({if(confirmDialog===dlg)dlg.dismiss()},30000L)
    }
}
