package ru.pocketpc.remote

import org.json.JSONObject

/** Labels are presentation only. Only opaque, fixed-width IDs ever leave the phone. */
internal data class QuickApp(val id:String,val name:String,val icon:String)

internal object QuickApps {
    const val MAX_ITEMS=12
    const val MAX_AGE_MS=12_000L // Three normal polling intervals; does not schedule a network request.
    private val idPattern=Regex("[0-9a-f]{32}")
    private val icons=setOf("app","browser","game","music")
    fun validId(id:String)=id.length==32 && idPattern.matches(id)
    fun fresh(sampledAt:Long,now:Long)=now-sampledAt in 0 until MAX_AGE_MS

    fun from(status:JSONObject?):List<QuickApp> {
        if(!ControlStatus.supports(status,"quick_launch"))return emptyList()
        val entries=status?.optJSONArray("apps")?:return emptyList()
        val result=ArrayList<QuickApp>(minOf(MAX_ITEMS,entries.length()))
        val seen=HashSet<String>()
        // Do not scan unbounded lists in search of more valid entries.
        for(i in 0 until minOf(entries.length(),MAX_ITEMS)){
            val entry=entries.optJSONObject(i)?:continue
            val id=entry.opt("id") as? String?:continue
            val name=entry.opt("name") as? String?:continue
            val icon=entry.opt("icon") as? String?:continue
            if(!validId(id) || icon !in icons || !validLabel(name) || !seen.add(id))continue
            result+=QuickApp(id,name,icon)
        }
        return result
    }

    private fun validLabel(name:String):Boolean {
        if(name.isEmpty() || name.length>80 || name.isBlank() || name.codePointCount(0,name.length)>40)return false
        var i=0
        while(i<name.length){
            val cp=name.codePointAt(i)
            if(Character.isISOControl(cp) || cp in 0xD800..0xDFFF || cp in 0x2028..0x202E ||
                cp in 0x2066..0x2069 || cp==0x061C || cp==0x200E || cp==0x200F)return false
            i+=Character.charCount(cp)
        }
        return true
    }
}
