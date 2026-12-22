package ru.pocketpc.remote

import java.nio.file.Files
import org.junit.Assert.*
import org.junit.Test
import java.io.IOException

class Audit123UpdateTest {
    private fun candidate(n:Long)=UpdateInfo("1.2."+n,n,"a".repeat(64),3)
    @Test fun channelWithdrawalsOnlyClearTheirOwnOffer(){
        val slots=UpdateOffers();val lan=candidate(10);val global=candidate(12)
        slots.set(AppUpdate.Source.LAN,lan);slots.set(AppUpdate.Source.PUBLIC,global);assertEquals(global,slots.best)
        slots.set(AppUpdate.Source.PUBLIC,null);assertEquals(lan,slots.best)
        slots.set(AppUpdate.Source.LAN,null);assertNull(slots.best)
        slots.set(AppUpdate.Source.PUBLIC,global);slots.set(AppUpdate.Source.LAN,null);assertEquals(global,slots.best)
    }
    @Test fun noMeteredDownloadWithoutExplicitConsent(){
        assertThrows(GlobalRelease.MeteredDownloadDeferred::class.java){GlobalRelease.requireDownloadNetwork(true,false)}
        GlobalRelease.requireDownloadNetwork(true,true);GlobalRelease.requireDownloadNetwork(false,false)
    }
    @Test fun failedDownloadAndFailedVerificationKeepLastKnownGoodFile(){
        val dir=Files.createTempDirectory("pcbuddy-stage-fixture").toFile()
        val old=dir.resolve("previous.apk").apply{writeText("known-good")};val next=dir.resolve("next.apk")
        try{
            assertThrows(IOException::class.java){AppUpdate.stage(dir,next,{it.writeText("partial");throw IOException("fixture")},{fail()})}
            assertEquals(listOf(old),dir.listFiles()!!.toList())
            assertThrows(IllegalArgumentException::class.java){AppUpdate.stage(dir,old,{it.writeText("bad")},{require(false)})}
            assertEquals("known-good",old.readText());assertEquals(listOf(old),dir.listFiles()!!.toList())
            AppUpdate.stage(dir,next,{it.writeText("approved")},{require(it.readText()=="approved")})
            assertEquals("approved",next.readText());assertEquals("known-good",old.readText())
        }finally{old.delete();next.delete();dir.delete()}
    }
}
