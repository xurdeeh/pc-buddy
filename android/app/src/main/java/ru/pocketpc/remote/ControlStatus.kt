package ru.pocketpc.remote

import org.json.JSONObject
import java.util.Locale

internal data class TimerReading(val action:String,val seconds:Int)
internal object ControlStatus {
    private val timed=setOf("sleep","restart","shutdown")
    fun supports(status:JSONObject?,name:String)=status?.optJSONObject("capabilities")?.opt(name)==true
    fun actionAllowed(action:String)=action=="lock" || action in timed
    fun validDelay(action:String,seconds:Int?)=seconds==null || (action in timed && seconds in 60..86400 && seconds%60==0)
    private fun integer(raw:Any?,max:Int):Int? {
        val n=when(raw){is Int->raw.toLong();is Long->raw;else->return null}
        return n.takeIf{it in 0..max.toLong()}?.toInt()
    }
    fun fanRpm(status:JSONObject?,kind:String):Int? {
        if(status==null || kind !in setOf("cpu","gpu") || (kind=="gpu" && gpuStale(status)))return null
        return integer(status.opt(kind+"_fan_rpm"),100000)
    }
    fun timer(status:JSONObject?):TimerReading? {
        val t=status?.optJSONObject("power_timer")?:return null
        val action=(t.opt("action") as? String)?.takeIf{it in timed}?:return null
        return TimerReading(action,integer(t.opt("remaining_seconds"),86400)?:return null)
    }
    fun clock(seconds:Int):String {
        val n=seconds.coerceIn(0,86400)
        return if(n>=3600)String.format(Locale.ROOT,"%d:%02d:%02d",n/3600,n/60%60,n%60)
            else String.format(Locale.ROOT,"%02d:%02d",n/60,n%60)
    }
    fun name(action:String):String=when(action){
        "shutdown"->"Выключить";"sleep"->"Сон";"restart"->"Перезагрузить";"lock"->"Заблокировать";else->error("Unsupported action")
    }
    fun scheduled(action:String):String=when(action){
        "shutdown"->"Выключение";"sleep"->"Переход в сон";"restart"->"Перезагрузка";else->error("Not a timer action")
    }
}
