package ru.pocketpc.remote

import android.graphics.Bitmap
import android.os.Handler
import android.os.Looper
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit

/** All fields are main-thread confined. One download in flight; at most the newest desired key waits. */
internal class ArtworkLoader(private val display:(Bitmap?)->Unit) {
    private data class Key(val api:RemoteApi,val id:String,val epoch:Int,val generation:Int)
    private var target:Key?=null
    private var revision=0L
    private var running=false
    private var attempts=0
    private var retryAt:Long?=null
    private var closed=false
    private val main=Handler(Looper.getMainLooper())
    private val io=ThreadPoolExecutor(0,1,20,TimeUnit.SECONDS,LinkedBlockingQueue<Runnable>(1))
    fun select(api:RemoteApi?,id:String?,epoch:Int,generation:Int){
        if(closed)return
        val next=if(api!=null && id!=null)Key(api,id,epoch,generation) else null
        if(next==target){pump();return}
        revision++;target=next;attempts=0;retryAt=null;display(null);pump()
    }
    fun clear(){select(null,null,0,0)}
    private fun pump(){
        val key=target?:return
        if(running || closed)return
        // At most one delayed retry on a subsequent status tick. No timer or retry storm.
        if(attempts>0 && (attempts>=2 || retryAt?.let{android.os.SystemClock.elapsedRealtime()>=it}!=true))return
        running=true;attempts++;retryAt=null;val stamp=revision
        io.execute{
            var transient=false
            val bitmap=try{key.api.artwork(key.id)?.let(ArtworkData::bitmap)}
            catch(e:HttpFailure){transient=e.status in setOf(404,408,409,429) || e.status in 500..599;null}
            catch(_:javax.net.ssl.SSLException){null}
            catch(_:java.io.IOException){transient=true;null}
            catch(_:Exception){null}
            main.post{
                running=false
                if(!closed && stamp==revision && key==target){
                    if(transient && attempts==1)retryAt=android.os.SystemClock.elapsedRealtime()+15_000L
                    display(bitmap)
                }else{bitmap?.recycle();pump()}
            }
        }
    }
    fun close(){clear();closed=true;io.shutdownNow()}
}
