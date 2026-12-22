@file:Suppress("DEPRECATION")
package ru.pocketpc.remote

import android.app.Activity
import android.content.Intent
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.hardware.Camera
import android.os.Bundle
import android.view.Gravity
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.WindowManager
import android.widget.Button
import android.widget.FrameLayout
import android.widget.TextView
import com.google.zxing.*
import com.google.zxing.common.HybridBinarizer
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.*

class QrActivity:Activity(),SurfaceHolder.Callback {
    private lateinit var screen:FrameLayout; private lateinit var surface:SurfaceView; private lateinit var note:TextView
    private var front=false;private var generation=0;private var camera:Camera?=null
    private val worker=Executors.newSingleThreadExecutor();private val reading=AtomicBoolean(false)
    private fun d(n:Int)=(n*resources.displayMetrics.density+0.5f).toInt()
    override fun onCreate(state:Bundle?){super.onCreate(state);window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        screen=FrameLayout(this);surface=SurfaceView(this);screen.addView(surface,FrameLayout.LayoutParams(-1,-1,Gravity.CENTER));surface.holder.addCallback(this)
        screen.addView(object:View(this){val border=Paint(1).apply{color=Color.rgb(172,243,205);style=Paint.Style.STROKE;strokeWidth=d(2).toFloat()}
            override fun onDraw(canvas:Canvas){val half=(min(width,height)*.35f);val x=width/2f;val y=height/2f
                canvas.drawRoundRect(x-half,y-half,x+half,y+half,d(18).toFloat(),d(18).toFloat(),border)}
        });note=TextView(this).apply{accessibilityLiveRegion=View.ACCESSIBILITY_LIVE_REGION_POLITE;text="Наведи камеру на QR-код на экране ПК";gravity=Gravity.CENTER;textSize=17f;setTextColor(Color.WHITE);setBackgroundColor(0xBC0D1418.toInt());setPadding(d(16),d(18),d(16),d(18))}
        val top=FrameLayout.LayoutParams(-1,-2,Gravity.TOP);screen.addView(note,top)
        val cancel=Button(this).apply{minimumHeight=d(48);text="Ввести код вручную";isAllCaps=false;setOnClickListener{setResult(RESULT_CANCELED);finish()}}
        val bot=FrameLayout.LayoutParams(-2,-2,Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL);bot.bottomMargin=d(32);screen.addView(cancel,bot)
        screen.setOnApplyWindowInsetsListener{v,i->v.setPadding(i.systemWindowInsetLeft,i.systemWindowInsetTop,i.systemWindowInsetRight,i.systemWindowInsetBottom);i}
        setContentView(screen)
    }
    override fun onResume(){super.onResume();front=true;if(surface.holder.surface.isValid)open()}
    override fun onPause(){front=false;releaseCamera();super.onPause()}
    override fun onDestroy(){worker.shutdownNow();super.onDestroy()}
    override fun surfaceCreated(holder:SurfaceHolder){open()}
    override fun surfaceChanged(holder:SurfaceHolder,f:Int,w:Int,h:Int){}
    override fun surfaceDestroyed(holder:SurfaceHolder){releaseCamera()}
    private fun releaseCamera(){generation++;camera?.let{c->runCatching{c.setPreviewCallback(null)};runCatching{c.stopPreview()};runCatching{c.release()}};camera=null}
    private fun open(){if(!front||camera!=null)return
        try{
            val info=Camera.CameraInfo();val id=(0 until Camera.getNumberOfCameras()).firstOrNull{Camera.getCameraInfo(it,info);info.facing==Camera.CameraInfo.CAMERA_FACING_BACK}?:0
            Camera.getCameraInfo(id,info);val c=Camera.open(id);camera=c;val p=c.parameters
            val size=p.supportedPreviewSizes.filter{it.width<=1280 && it.height<=960}.maxByOrNull{it.width*it.height}?:p.previewSize
            p.setPreviewSize(size.width,size.height)
            if(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE in p.supportedFocusModes.orEmpty())p.focusMode=Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE
            c.parameters=p
            val degrees=when(windowManager.defaultDisplay.rotation){Surface.ROTATION_90->90;Surface.ROTATION_180->180;Surface.ROTATION_270->270;else->0}
            val rot=if(info.facing==Camera.CameraInfo.CAMERA_FACING_BACK)(info.orientation-degrees+360)%360 else (360-(info.orientation+degrees)%360)%360
            c.setDisplayOrientation(rot);c.setPreviewDisplay(surface.holder)
            val long=if(rot%180==0)size.width else size.height;val high=if(rot%180==0)size.height else size.width
            screen.post{if(screen.width>0&&screen.height>0){val scale=max(screen.width.toFloat()/long,screen.height.toFloat()/high)
                surface.layoutParams=FrameLayout.LayoutParams((long*scale).toInt(),(high*scale).toInt(),Gravity.CENTER)}}
            val pass=generation;c.setPreviewCallback{data,_->if(data!=null&&!worker.isShutdown&&reading.compareAndSet(false,true)){
                // Legacy camera manages callback-buffer reuse: copy only the luminance plane.
                val pixels=data.copyOf(size.width*size.height)
                worker.execute{
                    val result=runCatching{val src=PlanarYUVLuminanceSource(pixels,size.width,size.height,0,0,size.width,size.height,false)
                        val reader=MultiFormatReader();reader.decode(BinaryBitmap(HybridBinarizer(src)),mapOf(DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE))).text}.getOrNull()
                    runOnUiThread{reading.set(false); if(pass==generation && front && !isFinishing && result!=null){
                        if(runCatching{Pairing.parse(result)}.isSuccess){setResult(RESULT_OK,Intent().putExtra("pair",result));finish()}
                        else note.text="Это не код пульта. Открой приглашение на компьютере."}}
                }
            }}
            c.startPreview()
        }catch(_:Exception){releaseCamera();note.text="Не удалось открыть камеру. Вернись и введи код вручную."}
    }
}