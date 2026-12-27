# Loaded by yt-dlp as a plugin, see download.rs. A downloaded "video" can really be a list of links
# that makes ffmpeg open files on this PC or on a server, so only real media formats are read.
import yt_dlp.postprocessor.ffmpeg as f
from yt_dlp.postprocessor.common import PostProcessor

ONLY = ['-format_whitelist', 'mov,matroska,mpegts,mpeg,aac,mp3,ogg,flac,wav,flv,avi,asf,ac3,eac3,amr,image2,concat']


class Popen(f.Popen):
    @classmethod
    def run(cls, cmd, *args, **kwargs):
        if '-i' in cmd:
            cmd = [a for c in cmd for a in ([*ONLY, c] if c == '-i' else [c])]
        else:  # ffprobe
            cmd = [cmd[0], *ONLY, *cmd[1:]]
        return super().run(cmd, *args, **kwargs)


f.Popen = Popen


class OnlyMediaPP(PostProcessor):
    """Does nothing. The app asks for it by name, so yt-dlp stops if this file did not load."""

    def run(self, info):
        return [], info
