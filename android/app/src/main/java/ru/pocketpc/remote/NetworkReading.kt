package ru.pocketpc.remote

import org.json.JSONObject

/** Total observed RX/TX bit rate of the PC's selected LAN adapter, not a speed test. */
internal data class NetworkReading(val kind:String,val downloadBps:Long,val uploadBps:Long) {
    companion object {
        const val MAX_BPS=1_000_000_000_000L
        fun from(status:JSONObject?):NetworkReading? {
            val value=status?.optJSONObject("network")?:return null
            val kind=value.opt("kind") as? String?:return null
            if(kind!="ethernet" && kind!="wifi")return null
            fun rate(key:String):Long? {
                val n=when(val raw=value.opt(key)){is Int->raw.toLong();is Long->raw;else->return null}
                return n.takeIf{it in 0..MAX_BPS}
            }
            return NetworkReading(kind,rate("download_bps")?:return null,rate("upload_bps")?:return null)
        }
    }
}

internal data class RateLabel(val value:String,val unit:String) {
    val text:String get()="$value $unit"
    companion object {
        fun format(bps:Long):RateLabel {
            require(bps in 0..NetworkReading.MAX_BPS)
            if(bps<1_000L)return RateLabel(bps.toString(),"бит/с")
            val (divisor,unit)=when {
                bps>=1_000_000_000L->1_000_000_000L to "Гбит/с"
                bps>=1_000_000L->1_000_000L to "Мбит/с"
                else->1_000L to "Кбит/с"
            }
            // One decimal at most; the smallest unit preserves exact nonzero rates.
            val tenths=(bps*10+divisor/2)/divisor
            val value=(tenths/10).toString()+if(tenths%10==0L)"" else ",${tenths%10}"
            return RateLabel(value,unit)
        }
    }
}
