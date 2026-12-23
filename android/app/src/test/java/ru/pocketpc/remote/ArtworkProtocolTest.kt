package ru.pocketpc.remote

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.security.MessageDigest
import java.util.Base64

class ArtworkProtocolTest {
    private val tiny=Base64.getDecoder().decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")
    private fun id(b:ByteArray)=MessageDigest.getInstance("SHA-256").digest(b).joinToString(""){"%02x".format(it)}
    private fun response(b:ByteArray)=JSONObject().put("artwork_id",id(b)).put("artwork_base64",Base64.getEncoder().encodeToString(b))
    @Test fun onlyCanonicalBoundedBytesMatchingThisCoverAreAccepted(){
        val hash=id(tiny);assertArrayEquals(tiny,ArtworkData.verified(response(tiny),hash))
        assertNull(ArtworkData.verified(response(tiny),"a".repeat(64)))
        assertNull(ArtworkData.verified(response(tiny).put("artwork_base64","%%%="),hash))
        assertNull(ArtworkData.verified(response(tiny).put("artwork_base64",Base64.getEncoder().encodeToString(tiny)+"\n"),hash))
        val oversized=ByteArray(40961);assertNull(ArtworkData.verified(response(oversized),id(oversized)))
        val fake=ByteArray(9){1};assertNull(ArtworkData.verified(response(fake),id(fake)))
    }
    @Test fun textIsOptionalBoundedAndCannotInjectBidirectionalControls(){
        val obj=JSONObject().put("title","\u202e \u0000").put("artist"," ").put("state","playing")
        val s=JSONObject().put("capabilities",JSONObject().put("media",true)).put("now_playing",obj)
        assertNull(NowPlaying.from(s));obj.put("title","🎵".repeat(300)).put("artist",42).put("artwork_id","https://example.com/art.png").put("state","invalid")
        val parsed=NowPlaying.from(s)!!
        assertEquals(256,parsed.title.codePointCount(0,parsed.title.length));assertEquals("",parsed.artist);assertNull(parsed.artworkId)
        assertEquals("unknown",parsed.state)
    }
}
