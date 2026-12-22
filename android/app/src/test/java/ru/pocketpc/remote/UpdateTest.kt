package ru.pocketpc.remote

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream

class UpdateTest {
    private val digest="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    private fun manifest()=JSONObject().put("ok",true).put("version","1.2.1").put("version_code",4).put("size",3L).put("sha256",digest)
    @Test fun exactArtifactPasses(){val i=UpdateInfo.parse(manifest());val bytes="abc".toByteArray();val out=ByteArrayOutputStream();i.copyAndVerify(ByteArrayInputStream(bytes),out);assertArrayEquals(bytes,out.toByteArray())}
    @Test fun mismatchedFilesNeverPass(){for(s in listOf("ab","abcd","abd")){val i=UpdateInfo.parse(manifest());assertThrows(IllegalArgumentException::class.java){i.copyAndVerify(ByteArrayInputStream(s.toByteArray()),ByteArrayOutputStream())}}}
    @Test fun metadataBoundsAndSyntax(){for(j in listOf(manifest().put("size",MAX_APK+1),manifest().put("size",-1),manifest().put("version_code",0),manifest().put("version_code",3.9),manifest().put("sha256","1".repeat(63)),manifest().put("version",""))){assertThrows(IllegalArgumentException::class.java){UpdateInfo.parse(j)}}}
    @Test fun measuredMoodsHaveDeterministicPriorityAndMissingValuesDoNotMeanIdle(){
        assertEquals(Mood.WAIT,moodFor(JSONObject()))
        assertEquals(Mood.WAIT,moodFor(JSONObject().put("gpu_percent",99).put("gpu_temp_c",99).put("gpu_sample_age_ms",10000)))
        assertEquals(Mood.NORMAL,moodFor(JSONObject().put("cpu_percent",0)))
        val j=JSONObject().put("cpu_percent",4).put("gpu_percent",8);assertEquals(Mood.IDLE,moodFor(j))
        j.put("gpu_percent",88);assertEquals(Mood.LOAD,moodFor(j));j.put("cpu_temp_c",88);assertEquals(Mood.HOT,moodFor(j))
    }
}
