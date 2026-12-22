package ru.pocketpc.remote

import java.util.Locale

/** Pure packet formatting and on-link math. Never accepts an arbitrary packet or destination. */
object Wake {
    const val PORT = 9
    fun macOrNull(raw:String?):String? {
        val s=raw?.trim()?:return null
        val plain=when {
            s.matches(Regex("[0-9A-Fa-f]{12}")) -> s
            s.matches(Regex("([0-9A-Fa-f]{2}:){5}[0-9A-Fa-f]{2}")) -> s.replace(":","")
            s.matches(Regex("([0-9A-Fa-f]{2}-){5}[0-9A-Fa-f]{2}")) -> s.replace("-","")
            else -> return null
        }
        if(plain.all{it=='0'} || plain.substring(0,2).toInt(16) and 1 != 0) return null
        return plain.uppercase(Locale.ROOT).chunked(2).joinToString(":")
    }
    fun packet(mac:String):ByteArray {
        val hw=requireNotNull(macOrNull(mac)).split(':').map{it.toInt(16).toByte()}
        return ByteArray(102){i->if(i<6)0xff.toByte() else hw[(i-6)%6]}
    }
    private fun addr(s:String):Long = s.split('.').fold(0L){v,b->(v shl 8) or b.toLong()}
    private fun printable(addr:Long)=(3 downTo 0).joinToString("."){((addr shr (it*8)) and 255L).toString()}
    fun broadcast(local:String,prefix:Int,peer:String):String? {
        if(!Pairing.isPrivateIPv4(local)||!Pairing.isPrivateIPv4(peer)||local==peer) return null
        val lower=when{local.startsWith("10.")->8;local.startsWith("172.")->12;else->16}
        if(prefix !in lower..30)return null
        val mask=(0xffffffffL shl (32-prefix)) and 0xffffffffL
        val a=addr(local);val b=addr(peer);val network=a and mask
        val end=network or (mask xor 0xffffffffL)
        if((b and mask)!=network || a==network || a==end || b==network || b==end)return null
        return printable(end)
    }
    fun matchesExpected(actual:String,registered:String?)=registered==null||actual==registered
}
